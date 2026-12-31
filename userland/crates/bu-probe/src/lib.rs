//! Bounded image probes. Keep the exact signature bytes for wipefs.
#![forbid(unsafe_code)]
pub mod devices;
pub mod entry;
mod foreign;
mod formats;
mod held;
mod lock;
mod loops;
mod many;
mod system;
mod tables;
pub mod tags;
mod target;
mod window;
use bu_uuid::Uuid;
use std::io::{self, Read, Seek, SeekFrom, Write};
pub use held::{held, loops_over, restore, Held, Known, WHOLE};
pub use lock::{lock, lock_briefly, Lock};
pub use system::system;
pub use target::{
    image, image_file, image_in_use, image_shared, in_use, is_behind_loop, is_divided, mount_point,
    need_devices, refuse_in_use, reread, sector, size, update, Refused, Use,
};
pub use window::{Source, Window};
#[derive(Clone, Debug)]
pub struct Signature {
    pub kind: &'static str,
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub uuid: String,
    pub label: Vec<u8>,
    pub boot_label: Vec<u8>,
    pub cluster_bytes: u64,
    pub version: String,
    pub block: u64,
    pub blocks: u64,
    pub partition: bool,
    /// Its checksum is wrong: the signature is there, but what it says is
    /// not to be trusted.
    pub damaged: bool,
    /// What a newer format says, as blkid's tags in the order it prints them.
    /// The older formats leave this empty.
    pub tags: Vec<(&'static str, Vec<u8>)>,
}

/// The bytes of the largest floppy disk that counts as one.
const FLOPPY: u64 = 1440 << 10;

/// The types `probe` can identify, in the order it looks for them.
pub const KINDS: [&str; 52] = [
    "crypto_LUKS",
    "linux_raid_member",
    "ddf_raid_member",
    "isw_raid_member",
    "promise_fasttrack_raid_member",
    "bcache",
    "bcachefs",
    "ceph_bluestore",
    "drbd",
    "LVM2_member",
    "DM_snapshot_cow",
    "DM_verity_hash",
    "ubi",
    "vdo",
    "BitLocker",
    "vfat",
    "swsuspend",
    "swap",
    "xfs",
    "xfs_external_log",
    "ext4",
    "ext3",
    "ext2",
    "jbd",
    "reiserfs",
    "reiser4",
    "jfs",
    "udf",
    "iso9660",
    "zfs_member",
    "hfsplus",
    "hfs",
    "ufs",
    "ntfs",
    "ReFS",
    "cramfs",
    "romfs",
    "minix",
    "gfs2",
    "ocfs2",
    "oracleasm",
    "squashfs",
    "squashfs3",
    "btrfs",
    "ubifs",
    "bfs",
    "nilfs2",
    "exfat",
    "f2fs",
    "apfs",
    "erofs",
    "breenfs",
];

impl Signature {
    /// filesystem, raid, crypto, or other.
    pub fn usage(&self) -> &'static str {
        match self.kind {
            "crypto_LUKS" | "DM_verity_hash" | "BitLocker" => "crypto",
            "linux_raid_member" | "ddf_raid_member" | "isw_raid_member" | "LVM2_member" | "drbd"
            | "promise_fasttrack_raid_member" | "ubi" => "raid",
            "swap" | "swsuspend" | "jbd" | "bcache" | "vdo" | "xfs_external_log" | "ceph_bluestore"
            | "DM_snapshot_cow" => "other",
            _ => "filesystem",
        }
    }
    /// The bytes that it has of the device, as far as its header says that.
    pub fn bytes(&self) -> Option<u64> {
        let number = |name| {
            let (_, text) = self.tags.iter().find(|(tag, _)| *tag == name)?;
            std::str::from_utf8(text).ok()?.parse::<u64>().ok()
        };
        let size = match self.kind {
            // Its size as a tag leaves out the log.
            "xfs" => number("FSLASTBLOCK")?.checked_mul(number("FSBLOCKSIZE")?),
            // The last sector is a copy of the first, and is not counted.
            "ntfs" => number("FSSIZE")?.checked_add(number("BLOCK_SIZE")?),
            _ if self.blocks > 0 => self.block.checked_mul(self.blocks),
            _ => number("FSSIZE"),
        };
        size.filter(|size| *size > 0)
    }
}
fn signature(kind: &'static str, offset: u64, bytes: &[u8]) -> Signature {
    Signature {
        kind,
        offset,
        bytes: bytes.to_vec(),
        uuid: String::new(),
        label: Vec::new(),
        boot_label: Vec::new(),
        cluster_bytes: 0,
        version: String::new(),
        block: 0,
        blocks: 0,
        partition: tables::ORDER.contains(&kind),
        damaged: false,
        tags: Vec::new(),
    }
}
fn u16at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn u32at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn label(b: &[u8]) -> Vec<u8> {
    let mut v = b.split(|&c| c == 0).next().unwrap_or_default().to_vec();
    while v.last() == Some(&b' ') {
        v.pop();
    }
    v
}
fn uuid(b: &[u8], guid: bool) -> String {
    let mut id: [u8; 16] = b[..16].try_into().unwrap();
    if id == [0; 16] {
        return String::new();
    }
    if guid {
        id[..4].reverse();
        id[4..6].reverse();
        id[6..8].reverse();
    }
    Uuid(id).to_string()
}
fn fat(b: &[u8]) -> Option<Signature> {
    let sector = u16at(b, 11);
    let cluster = b[13];
    let reserved = u16at(b, 14);
    let copies = b[16];
    if !matches!(sector, 512 | 1024 | 2048 | 4096)
        || !cluster.is_power_of_two()
        || reserved == 0
        || copies == 0
    {
        return None;
    }
    let mut total = u32::from(u16at(b, 19));
    if total == 0 {
        total = u32at(b, 32)
    }
    let mut sectors = u32::from(u16at(b, 22));
    let large = sectors == 0;
    if large {
        sectors = u32at(b, 36)
    }
    let root = (u32::from(u16at(b, 17)) * 32).div_ceil(u32::from(sector));
    let data = total
        .checked_sub(u32::from(reserved) + root)?
        .checked_sub(sectors.checked_mul(copies.into())?)?;
    if data == 0 || sectors == 0 {
        return None;
    }
    let (pos, mut version) = if large {
        (82, "FAT32")
    } else if data / u32::from(cluster) < 4085 {
        (54, "FAT12")
    } else {
        (54, "FAT16")
    };
    let magic = &b[pos..pos + 8];
    let mut sig = if matches!(magic, b"FAT32   " | b"FAT16   " | b"FAT12   ") {
        version = match magic {
            b"FAT32   " => "FAT32",
            b"FAT16   " => "FAT16",
            _ => "FAT12",
        };
        signature("vfat", pos as u64, magic)
    } else if b[510..512] == [85, 170] && matches!(b[0], 0xe9 | 0xeb) {
        signature("vfat", 510, &b[510..512])
    } else {
        return None;
    };
    sig.version = version.into();
    sig.block = sector.into();
    sig.blocks = total.into();
    sig.cluster_bytes = sig.block * u64::from(cluster);
    if matches!(b[pos - 16], 0x28 | 0x29) {
        let id = u32at(b, pos - 15);
        if id != 0 {
            sig.uuid = format!("{:04X}-{:04X}", id >> 16, id & 65535)
        }
        sig.label = label(&b[pos - 11..pos]);
        if sig.label == b"NO NAME" {
            sig.label.clear()
        }
    }
    sig.boot_label = sig.label.clone();
    Some(sig)
}

// FAT12/16 have a fixed root. Inspect the first root cluster on FAT32.
fn root_label(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Option<Vec<u8>>> {
    let sector = u64::from(u16at(b, 11));
    let copies = u64::from(b[16]);
    let reserved = u64::from(u16at(b, 14));
    let sectors = u64::from(u16at(b, 22));
    let (start, len) = if sectors == 0 {
        let Some(index) = u32at(b, 44).checked_sub(2) else {
            return Ok(None);
        };
        let cluster = u64::from(b[13]);
        (
            reserved + copies * u64::from(u32at(b, 36)) + u64::from(index) * cluster,
            sector * cluster,
        )
    } else {
        (reserved + copies * sectors, u64::from(u16at(b, 17)) * 32)
    };
    let offset = start * sector;
    if offset + len > size {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = [0; 4096];
    let mut left = len as usize;
    while left > 0 {
        let n = left.min(buf.len());
        f.read_exact(&mut buf[..n])?;
        for entry in buf[..n].chunks_exact(32) {
            if entry[0] == 0 {
                return Ok(None);
            }
            if entry[0] != 0xe5 && entry[11] == 8 {
                return Ok(Some(label(&entry[..11])));
            }
        }
        left -= n;
    }
    Ok(None)
}
/// A version 1 swap area: the header after 1024 bytes of boot code, and the
/// signature in the last ten bytes of the first page, whatever its size. While
/// the memory of a system that sleeps is in it, it has another signature.
fn swap(b: &[u8]) -> Option<Signature> {
    const MARKS: [&str; 5] = ["SWAPSPACE2", "S1SUSPEND", "S2SUSPEND", "ULSUSPEND", "LINHIB0001"];
    let (page, mark) = [4096, 8192, 16384, 32768, 65536].into_iter().find_map(|page| {
        let end = b.get(page - 10..page)?;
        let mark = MARKS.into_iter().find(|mark| end.starts_with(mark.as_bytes()))?;
        Some((page, mark))
    })?;
    if mark != MARKS[0] {
        let mut s = signature("swsuspend", page as u64 - 10, mark.as_bytes());
        s.tag("LABEL", label(&b[1052..1068]));
        s.id(uuid(&b[1036..], false));
        s.version(mark.to_ascii_lowercase());
        return Some(s);
    }
    // The computer that made it has its own order of bytes.
    let big = b[1024..1028] == [0, 0, 0, 1];
    if !big && u32at(b, 1024) != 1 {
        return None;
    }
    let mut s = signature("swap", page as u64 - 10, b"SWAPSPACE2");
    s.uuid = uuid(&b[1036..], false);
    s.label = label(&b[1052..1068]);
    s.version = "1".into();
    s.block = page as u64;
    s.blocks = u64::from(foreign::number(b, 1028, big)) + 1;
    s.tag("ENDIANNESS", foreign::order(big));
    s.number("FSBLOCKSIZE", s.block);
    s.number("FSSIZE", (s.blocks - 1) * s.block);
    s.number("FSLASTBLOCK", s.blocks);
    s.tag("LABEL", s.label.clone());
    s.tag("UUID", s.uuid.clone());
    s.tag("VERSION", "1");
    Some(s)
}
/// What a device holds, of the kinds that `wanted` allows: one signature at
/// most that is not a partition table's, then those of its table. A damaged
/// one does not count, and where two contradict each other, neither does. On
/// what is no larger than a floppy disk, the first in the order of KINDS does.
pub fn identify_as(
    f: &mut impl Source,
    wanted: impl Fn(&Signature) -> bool,
) -> io::Result<Vec<Signature>> {
    let mut found = probe(f)?;
    found.retain(|s| !s.damaged);
    let has = |found: &[Signature], kind| found.iter().any(|s| s.kind == kind);
    // A GPT needs its protective MBR, which then only stands for it. With
    // another MBR, or with none, the GPT is what is left of an older table.
    if has(&found, "gpt") {
        let protected = has(&found, "PMBR");
        found.retain(|s| s.kind != if protected { "PMBR" } else { "gpt" });
    }
    // The boot sectors of these end as a partition table does.
    if has(&found, "ntfs") || has(&found, "exfat") {
        found.retain(|s| s.kind != "dos");
    }
    // One table counts. The map of an old Mac beside another one is for the few that look for
    // it, as on a disc that every computer starts from.
    if let Some(kind) = tables::ORDER.into_iter().find(|kind| has(&found, kind)) {
        found.retain(|s| !s.partition || s.kind == kind);
    }
    found.retain(|s| s.partition || wanted(s));
    // The data in an encrypted volume, or in a member of an array, starts
    // where it likes and can look like anything.
    let container = |s: &Signature| matches!(s.usage(), "raid" | "crypto");
    if let Some(first) = found.iter().position(container) {
        return Ok(vec![found.swap_remove(first)]);
    }
    found.dedup_by_key(|s| s.kind);
    let several = found.iter().filter(|s| !s.partition).count() > 1;
    if several && f.seek(SeekFrom::End(0))? > FLOPPY {
        found.retain(|s| s.partition);
    } else if several {
        found.retain({
            let mut first = true;
            move |s| s.partition || std::mem::take(&mut first)
        });
    }
    Ok(found)
}

/// What a device holds, whatever its kind.
pub fn identify(f: &mut impl Source) -> io::Result<Vec<Signature>> {
    identify_as(f, |_| true)
}

/// Find every signature. This reads the first 80 KiB, labels where the header
/// says they are, and the places of backups and of headers at the end.
pub fn probe(f: &mut impl Source) -> io::Result<Vec<Signature>> {
    let size = f.seek(SeekFrom::End(0))?;
    f.rewind()?;
    let mut b = vec![0; size.min(81920) as usize];
    f.read_exact(&mut b)?;
    let mut out = Vec::new();
    if b.len() < 512 {
        return Ok(out);
    }
    // Nothing but a partition table is as small as two sectors.
    let whole = b.len() > 1024;
    if let Some(mut s) = fat(&b).filter(|_| whole) {
        if let Some(name) = root_label(f, &b, size)? {
            s.label = name;
        }
        out.push(s.clone());
        for (offset, bytes) in [(0, &b[..1]), (510, &b[510..512])] {
            // The jump says something only with the signature of a boot sector.
            let present = b[510..512] == [85, 170] && (offset > 0 || matches!(b[0], 0xe9 | 0xeb));
            if present && offset != s.offset {
                out.push(Signature {
                    offset,
                    bytes: bytes.to_vec(),
                    ..s.clone()
                });
            }
        }
    }
    if b.len() >= 2048 {
        let sb = &b[1024..];
        if u16at(sb, 56) == 0xef53 && u32at(sb, 24) <= 6 {
            let kind = if u32at(sb, 96) & 0x2c0 != 0 || u32at(sb, 100) & 0x78 != 0 {
                "ext4"
            } else if u32at(sb, 92) & 4 != 0 {
                "ext3"
            } else {
                "ext2"
            };
            let kind = if u32at(sb, 96) & 8 != 0 { "jbd" } else { kind };
            let mut s = signature(kind, 1080, &sb[56..58]);
            let summed = u32at(sb, 100) & 0x400 != 0;
            s.damaged = summed && formats::crc32c(!0, &sb[..1020]) != u32at(sb, 1020);
            s.block = 1024 << u32at(sb, 24);
            s.blocks = u32at(sb, 4).into();
            // With 64-bit numbers of blocks, the high half stands apart.
            if u32at(sb, 96) & 0x80 != 0 {
                s.blocks |= u64::from(u32at(sb, 336)) << 32;
            }
            s.tag("LABEL", label(&sb[120..136]));
            s.id(uuid(&sb[104..], false));
            if kind != "jbd" && u32at(sb, 92) & 4 != 0 {
                s.tag("EXT_JOURNAL", uuid(&sb[208..], false));
            }
            if kind == "ext3" {
                s.tag("SEC_TYPE", "ext2");
            }
            s.version(format!("{}.{}", u32at(sb, 76), u16at(sb, 62)));
            s.number("FSBLOCKSIZE", s.block);
            s.number("BLOCK_SIZE", s.block);
            s.number("FSLASTBLOCK", s.blocks);
            s.number("FSSIZE", s.blocks.saturating_mul(s.block));
            if kind == "jbd" {
                s.tag("LOGUUID", s.uuid.clone());
            }
            out.push(s);
        }
    }
    // A swap area has ten pages or more.
    if let Some(s) = swap(&b).filter(|_| size >= 40960) {
        out.push(s)
    }
    if whole {
        out.extend(formats::find(f, &b, size)?);
        out.extend(foreign::find(f, &b, size)?);
        // These controllers have whole disks. At the end of one, the mark is also in the
        // last partition, whose file system it says nothing about.
        if !f.is_partition() {
            out.extend(many::makers(f, size)?);
        }
    }
    let rank = |s: &Signature| KINDS.iter().position(|kind| *kind == s.kind);
    out.sort_by_key(rank);
    let blocks = size / 4096;
    if blocks >= 20 {
        for block in (16..20).chain(blocks - 4..blocks) {
            let offset = block * 4096;
            let mut sb = [0; 264];
            f.seek(SeekFrom::Start(offset))?;
            f.read_exact(&mut sb)?;
            if &sb[..8] == b"BREENFSS" && !out.iter().any(|s| s.offset == offset) {
                let mut s = signature("breenfs", offset, &sb[..8]);
                s.label = label(&sb[200..]);
                s.uuid = uuid(&sb[16..], false);
                s.block = 4096;
                out.push(s);
            }
        }
    }
    for sector in [512, 4096] {
        if size < sector * 3 {
            continue;
        }
        for offset in [sector, size - sector] {
            out.extend(formats::gpt(f, sector, offset, size)?);
        }
    }
    if b[510..512] == [85, 170]
        && fat(&b).is_none()
        && (0..4).all(|i| matches!(b[446 + 16 * i], 0 | 128))
    {
        let protected = (0..4).any(|i| b[450 + 16 * i] == 0xee);
        let mut s = signature(if protected { "PMBR" } else { "dos" }, 510, &b[510..512]);
        let id = u32at(&b, 440);
        if id != 0 && !protected {
            s.uuid = format!("{id:08x}")
        }
        let first = out.iter().position(|s| s.partition && !protected);
        out.insert(first.unwrap_or(out.len()), s)
    }
    // "Inside Macintosh: Devices", 3: the driver descriptor map says how long a block is, and the
    // next block has the first entry of the partition map, with the newer sign or the older one.
    let block = usize::from(formats::be16(&b, 2));
    if b.starts_with(b"ER") && matches!(b.get(block..block + 2), Some(b"PM" | b"TS")) && block > 0 {
        out.push(signature("mac", 0, b"ER"));
    }
    for s in tables::find(&b, size) {
        let later = |o: &Signature| tables::rank(o.kind) > tables::rank(s.kind);
        let at = out.iter().position(|o| o.partition && later(o)).unwrap_or(out.len());
        out.insert(at, s);
    }
    if out.iter().any(fills_the_start) {
        out.retain(|s| !by_chance(s));
    }
    Ok(out)
}
/// Whether nothing but a number of two bytes speaks for a type. One in 8192 is right by
/// chance. Every other type has a checksum, a longer number, or two bytes with a second field
/// that can only be right together with them, as ext has the size of its blocks.
fn by_chance(s: &Signature) -> bool {
    s.kind == "minix" && s.version != "3"
}
/// Whether another type keeps something of its own where such a number would be, from byte 1024
/// on. There it can be a count of free inodes, a UUID, an entry of a table, or data, which have
/// any value. A header before that point has the rest of the device after it. What begins later
/// leaves the start to others, as btrfs does, and there both can be real. A type that is damaged
/// itself speaks against no other.
fn fills_the_start(s: &Signature) -> bool {
    let table = s.partition && !matches!(s.kind, "gpt" | "mac");
    !s.damaged && !by_chance(s) && !table && (s.offset < 2048 || matches!(s.kind, "swap" | "swsuspend"))
}
pub fn erase(f: &mut (impl Read + Write + Seek), s: &Signature) -> io::Result<()> {
    f.seek(SeekFrom::Start(s.offset))?;
    let mut old = vec![0; s.bytes.len()];
    f.read_exact(&mut old)?;
    if old != s.bytes {
        return Err(io::Error::other("signature changed"));
    }
    f.seek(SeekFrom::Start(s.offset))?;
    f.write_all(&vec![0; old.len()])
}
