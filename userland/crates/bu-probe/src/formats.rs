//! File systems, encrypted volumes, and members of volume groups and arrays
//! that are recognized by their headers alone. Their layouts are those of the
//! published formats: XFS Algorithms and Data Structures, the btrfs on-disk
//! format, the LUKS1 and LUKS2 specifications, the exFAT specification, and the
//! kernel's documentation of erofs, f2fs, md, and dm-verity.
use crate::{Signature, label, signature, u16at, u32at, uuid};
use std::io::{self, Read, Seek, SeekFrom};

pub(crate) fn u64at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}
pub(crate) fn be16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}
pub(crate) fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap())
}
fn be64(b: &[u8], i: usize) -> u64 {
    u64::from_be_bytes(b[i..i + 8].try_into().unwrap())
}

/// CRC-32C from a start value, without the usual inversion at either end.
pub(crate) fn crc32c(start: u32, bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let (mut c, mut bit) = (i as u32, 0);
            while bit < 8 {
                c = if c & 1 == 1 {
                    c >> 1 ^ 0x82f6_3b78
                } else {
                    c >> 1
                };
                bit += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };
    let step = |c: u32, &b: &u8| c >> 8 ^ TABLE[(c as u8 ^ b) as usize];
    bytes.iter().fold(start, step)
}

/// The same with four bytes read as zeros, where the checksum itself is.
fn crc32c_without(bytes: &[u8], at: usize) -> u32 {
    let c = crc32c(crc32c(!0, &bytes[..at]), &[0; 4]);
    crc32c(c, &bytes[at + 4..])
}

/// A label in UTF-16, up to its first NUL.
pub(crate) fn wide(b: &[u8]) -> Vec<u8> {
    let units = b.chunks_exact(2).map(|c| u16at(c, 0));
    let units: Vec<u16> = units.take_while(|&u| u != 0).collect();
    String::from_utf16_lossy(&units).into_bytes()
}

/// `len` bytes at `offset`, or None where the image ends before that.
pub(crate) fn read(
    f: &mut (impl Read + Seek),
    size: u64,
    offset: u64,
    len: usize,
) -> io::Result<Option<Vec<u8>>> {
    if offset.checked_add(len as u64).is_none_or(|end| end > size) {
        return Ok(None);
    }
    let mut b = vec![0; len];
    f.seek(SeekFrom::Start(offset))?;
    f.read_exact(&mut b)?;
    Ok(Some(b))
}

impl Signature {
    /// Add a tag in the order that blkid prints them. An empty one is left out.
    pub(crate) fn tag(&mut self, name: &'static str, value: impl Into<Vec<u8>>) {
        let value = value.into();
        if name == "LABEL" {
            self.label = value.clone();
        }
        if !value.is_empty() {
            self.tags.push((name, value));
        }
    }
    pub(crate) fn number(&mut self, name: &'static str, value: u64) {
        self.tag(name, value.to_string());
    }
    pub(crate) fn id(&mut self, value: String) {
        self.tag("UUID", value.clone());
        self.uuid = value;
    }
    pub(crate) fn version(&mut self, value: String) {
        self.tag("VERSION", value.clone());
        self.version = value;
    }
}

pub(crate) fn find(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Vec<Signature>> {
    let mut found = luks(f, b, size)?;
    // Nothing the size of a floppy disk is a member of anything.
    if size > crate::FLOPPY {
        found.extend(raid(f, size)?);
        found.extend(lvm(b));
    }
    if size >= 1 << 20 {
        found.extend(btrfs(b));
    }
    let simple = [verity, xfs, squashfs, f2fs, erofs];
    found.extend(simple.iter().filter_map(|probe| probe(b)));
    found.extend(ntfs(f, b, size)?);
    found.extend(exfat(f, b, size)?);
    Ok(found)
}

/// The header of a GUID partition table. It is damaged unless its two
/// checksums are right and it describes this disk and no larger one.
pub(crate) fn gpt(
    f: &mut (impl Read + Seek),
    sector: u64,
    offset: u64,
    size: u64,
) -> io::Result<Option<Signature>> {
    let Some(b) = read(f, size, offset, sector as usize)? else {
        return Ok(None);
    };
    if !b.starts_with(b"EFI PART") {
        return Ok(None);
    }
    let mut s = signature("gpt", offset, &b[..8]);
    s.uuid = uuid(&b[56..], true);
    s.damaged = !gpt_is_whole(f, &b, sector, offset, size)?;
    Ok(Some(s))
}

fn gpt_is_whole(
    f: &mut (impl Read + Seek),
    b: &[u8],
    sector: u64,
    offset: u64,
    size: u64,
) -> io::Result<bool> {
    let (len, sum) = (u32at(b, 12) as usize, u32at(b, 16));
    let Some(head) = b.get(..len).filter(|_| len >= 92) else {
        return Ok(false);
    };
    let mut head = head.to_vec();
    head[16..20].fill(0);
    let sectors = size / sector;
    let (first, last) = (u64at(b, 40), u64at(b, 48));
    // 128 entries of 128 bytes, or more in a table that is made to grow.
    let entries = u64::from(u32at(b, 80)) * u64::from(u32at(b, 84));
    if bu_crc::crc32(0, &head) != sum
        || u64at(b, 24) != offset / sector
        || first > last
        || last >= sectors
        || entries == 0
        || entries > 4 << 20
    {
        return Ok(false);
    }
    let at = u64at(b, 72).saturating_mul(sector);
    let table = read(f, size, at, entries as usize)?;
    Ok(table.is_some_and(|table| bu_crc::crc32(0, &table) == u32at(b, 88)))
}

/// LUKS1 and LUKS2. The second header of LUKS2 is at one of nine places.
fn luks(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Vec<Signature>> {
    let header = |offset: u64, h: &[u8]| {
        let mut s = signature("crypto_LUKS", offset, &h[..6]);
        let version = be16(h, 6);
        s.version(version.to_string());
        if matches!(version, 1 | 2) {
            s.id(String::from_utf8_lossy(&label(&h[168..208])).into_owned());
        }
        if version == 2 {
            s.tag("LABEL", label(&h[24..72]));
            s.tag("SUBSYSTEM", label(&h[208..256]));
        }
        s
    };
    let mut found = Vec::new();
    if b.starts_with(b"LUKS\xba\xbe") {
        found.push(header(0, b));
    }
    for power in 14..=22 {
        if let Some(h) = read(f, size, 1 << power, 512)? {
            if h.starts_with(b"SKUL\xba\xbe") && be16(&h, 6) == 2 {
                found.push(header(1 << power, &h));
                break;
            }
        }
    }
    Ok(found)
}

/// A member of a Linux software RAID array: metadata 1.0 near the end, 1.1 at
/// the start, 1.2 after 4 KiB, or 0.90 near the end.
fn raid(f: &mut (impl Read + Seek), size: u64) -> io::Result<Vec<Signature>> {
    const MAGIC: u32 = 0xa92b_4efc;
    let mut found = Vec::new();
    let last = (size / 512)
        .checked_sub(16)
        .map(|sector| (sector & !7) * 512);
    for (minor, offset) in [(0, last), (1, Some(0)), (2, Some(4096))] {
        let Some(offset) = offset else { continue };
        let Some(h) = read(f, size, offset, 1024)? else {
            continue;
        };
        if u32at(&h, 0) != MAGIC || u32at(&h, 4) != 1 || u64at(&h, 144) != offset / 512 {
            continue;
        }
        let mut s = signature("linux_raid_member", offset, &h[..4]);
        s.id(uuid(&h[16..], false));
        s.tag("UUID_SUB", uuid(&h[168..], false));
        s.tag("LABEL", label(&h[32..64]));
        s.version(format!("1.{minor}"));
        // The sum of all words, the roles of the devices included.
        let end = 256 + 2 * u32at(&h, 220) as usize;
        s.damaged = match read(f, size, offset, end.min(4096))? {
            Some(h) if end <= 4096 => {
                let words = h.chunks(4).map(|c| match c.len() {
                    4 => u64::from(u32at(c, 0)),
                    _ => u64::from(u16at(c, 0)),
                });
                let sum = words.sum::<u64>() - u64::from(u32at(&h, 216));
                (sum as u32).wrapping_add((sum >> 32) as u32) != u32at(&h, 216)
            }
            _ => true,
        };
        found.push(s);
    }
    if let Some(offset) = (size & !0xffff).checked_sub(0x1_0000) {
        let h = read(f, size, offset, 4096)?.unwrap_or_default();
        let little = h.starts_with(&MAGIC.to_le_bytes());
        if little || h.starts_with(&MAGIC.to_be_bytes()) {
            let word = |i: usize| match little {
                true => u32at(&h, 4 * i),
                false => be32(&h, 4 * i),
            };
            // Metadata that belongs to a partition at the end of a disk seems
            // to be the disk's too, but its array does not fit in front of it.
            if word(1) == 0 && u64::from(word(8)) * 1024 <= offset {
                let mut s = signature("linux_raid_member", offset, &h[..4]);
                s.version(format!("{}.{}.{}", word(1), word(2), word(3)));
                let id: Vec<u8> = [5, 13, 14, 15]
                    .iter()
                    .flat_map(|&i| word(i).to_be_bytes())
                    .collect();
                s.id(uuid(&id, false));
                found.push(s);
            }
        }
    }
    Ok(found)
}

/// An LVM2 physical volume: a label in one of the first four sectors.
fn lvm(b: &[u8]) -> Option<Signature> {
    let sectors = b.chunks_exact(512).take(4).enumerate();
    let is_label = |s: &[u8]| s.starts_with(b"LABELONE") && &s[24..32] == b"LVM2 001";
    let (n, sector) = sectors.into_iter().find(|(_, s)| is_label(s))?;
    let header = u32at(sector, 20) as usize;
    let id = sector.get(header..header + 32)?;
    let mut s = signature("LVM2_member", n as u64 * 512 + 24, &sector[24..32]);
    // Groups of 6, 4, 4, 4, 4, 4, and 6 characters.
    let mut text = String::new();
    for (i, &c) in id.iter().enumerate() {
        if matches!(i, 6 | 10 | 14 | 18 | 22 | 26) {
            text.push('-');
        }
        text.push(char::from(c));
    }
    s.id(text);
    s.version("LVM2 001".into());
    // A CRC-32 with a start value of its own, and no inversion at the end.
    let sum = !bu_crc::crc32(!0xf597_a6cf, &sector[20..]);
    s.damaged = sum != u32at(sector, 16) || u64at(sector, 8) != n as u64;
    Some(s)
}

fn verity(b: &[u8]) -> Option<Signature> {
    if !b.starts_with(b"verity\0\0") || u32at(b, 8) != 1 {
        return None;
    }
    let mut s = signature("DM_verity_hash", 0, &b[..8]);
    s.id(uuid(&b[16..], false));
    s.version("1".into());
    Some(s)
}

fn xfs(b: &[u8]) -> Option<Signature> {
    if !b.starts_with(b"XFSB") {
        return None;
    }
    let (block, sector) = (be32(b, 4), be16(b, 102));
    let groups = be32(b, 88);
    if !block.is_power_of_two()
        || !(512..=65536).contains(&block)
        || !sector.is_power_of_two()
        || !(512..=32768).contains(&sector)
        || groups == 0
    {
        return None;
    }
    let blocks = be64(b, 8);
    // A log inside the file system holds no files.
    let log = if be64(b, 48) == 0 { 0 } else { be32(b, 96) };
    let mut s = signature("xfs", 0, &b[..4]);
    s.tag("LABEL", label(&b[108..120]));
    s.id(uuid(&b[32..], false));
    let usable = blocks.saturating_sub(log.into());
    s.number("FSSIZE", usable.saturating_mul(block.into()));
    s.number("FSLASTBLOCK", blocks);
    s.number("FSBLOCKSIZE", block.into());
    s.number("BLOCK_SIZE", sector.into());
    // Version 5 has a checksum over the sector.
    if be16(b, 100) & 15 == 5 {
        let b = b.get(..sector.into())?;
        s.damaged = !crc32c_without(b, 224) != u32at(b, 224);
    }
    Some(s)
}

fn squashfs(b: &[u8]) -> Option<Signature> {
    if !b.starts_with(b"hsqs") {
        return None;
    }
    let (major, minor) = (u16at(b, 28), u16at(b, 30));
    let kind = if major < 4 { "squashfs3" } else { "squashfs" };
    let mut s = signature(kind, 0, &b[..4]);
    s.version(format!("{major}.{minor}"));
    let block = if major < 4 { 1024 } else { u32at(b, 12) };
    s.number("FSBLOCKSIZE", block.into());
    s.number("BLOCK_SIZE", block.into());
    if major < 4 {
        s.tag("ENDIANNESS", "LITTLE");
    } else {
        s.number("FSSIZE", u64at(b, 40));
    }
    Some(s)
}

fn btrfs(b: &[u8]) -> Option<Signature> {
    let sb = b.get(0x1_0000..0x1_1000)?;
    if &sb[64..72] != b"_BHRfS_M" {
        return None;
    }
    let mut s = signature("btrfs", 0x1_0040, &sb[64..72]);
    s.tag("LABEL", label(&sb[299..555]));
    s.id(uuid(&sb[32..], false));
    s.tag("UUID_SUB", uuid(&sb[267..], false));
    let (total, sector) = (u64at(sb, 112), u32at(sb, 144));
    s.number("FSBLOCKSIZE", sector.into());
    s.number("BLOCK_SIZE", sector.into());
    s.number("FSLASTBLOCK", total / u64::from(sector.max(1)));
    s.number("FSSIZE", total);
    // Type 0 is CRC-32C. The others are not checked.
    let sum = !crc32c(!0, &sb[32..]);
    s.damaged = u64at(sb, 48) != 0x1_0000 || u16at(sb, 196) == 0 && sum != u32at(sb, 0);
    Some(s)
}

fn f2fs(b: &[u8]) -> Option<Signature> {
    let sb = b.get(1024..3072)?;
    if u32at(sb, 0) != 0xf2f5_2010 || u32at(sb, 16) > 31 {
        return None;
    }
    let mut s = signature("f2fs", 1024, &sb[..4]);
    s.tag("LABEL", wide(&sb[124..1148]));
    s.id(uuid(&sb[108..], false));
    s.version(format!("{}.{}", u16at(sb, 4), u16at(sb, 6)));
    let block = 1u64 << u32at(sb, 16);
    s.number("FSBLOCKSIZE", block);
    s.number("BLOCK_SIZE", block);
    s.number("FSSIZE", u64at(sb, 36).saturating_mul(block));
    Some(s)
}

fn erofs(b: &[u8]) -> Option<Signature> {
    let sb = b.get(1024..1152)?;
    let shift = sb[12];
    if u32at(sb, 0) != 0xe0f5_e1e2 || !(9..=16).contains(&shift) {
        return None;
    }
    let block = 1u64 << shift;
    let mut s = signature("erofs", 1024, &sb[..4]);
    s.tag("LABEL", label(&sb[64..80]));
    s.id(uuid(&sb[48..], false));
    s.number("FSBLOCKSIZE", block);
    s.number("BLOCK_SIZE", block);
    s.number("FSSIZE", u64::from(u32at(sb, 36)) << shift);
    // The checksum runs to the end of the block.
    if u32at(sb, 8) & 1 != 0 {
        let end = if block > 1024 {
            block as usize
        } else {
            1024 + block as usize
        };
        let b = b.get(1024..end)?;
        s.damaged = crc32c_without(b, 4) != u32at(b, 4);
    }
    Some(s)
}

/// NTFS keeps its label in the fourth record of the master file table, as the
/// attribute $VOLUME_NAME.
fn ntfs(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Option<Signature>> {
    if &b[3..11] != b"NTFS    " {
        return Ok(None);
    }
    let sector = u64::from(u16at(b, 11));
    // Over 128, both counts are powers of two of a negative number of bits.
    let cluster = match b[13] {
        n @ 0..=128 => sector * u64::from(n),
        n => sector << (256 - u32::from(n)).min(31),
    };
    let record = match b[64] {
        n @ 0..=127 => cluster * u64::from(n),
        n => 1 << (256 - u32::from(n)).min(31),
    };
    if !matches!(sector, 256 | 512 | 1024 | 2048 | 4096)
        || !cluster.is_power_of_two()
        || !(256..=65536).contains(&record)
    {
        return Ok(None);
    }
    let Some(table) = u64at(b, 48).checked_mul(cluster) else {
        return Ok(None);
    };
    let record_at = |n| table.saturating_add(n * record);
    let mut records = Vec::new();
    for n in [0, 3] {
        match read(f, size, record_at(n), record as usize)? {
            Some(r) if r.starts_with(b"FILE") => records.push(r),
            _ => return Ok(None),
        }
    }
    let volume = &records[1];
    let mut name = Vec::new();
    let mut at = usize::from(u16at(volume, 20));
    while let Some(head) = volume.get(at..at + 24) {
        let (kind, len) = (u32at(head, 0), u32at(head, 4) as usize);
        if kind == u32::MAX || len < 24 {
            break;
        }
        if kind == 0x60 {
            let start = at + usize::from(u16at(head, 20));
            let value = volume.get(start..start.saturating_add(u32at(head, 16) as usize));
            name = wide(value.unwrap_or_default());
            break;
        }
        at = at.saturating_add(len);
    }
    let mut s = signature("ntfs", 3, &b[3..11]);
    s.tag("LABEL", name);
    s.number("FSBLOCKSIZE", cluster);
    s.number("BLOCK_SIZE", sector);
    s.number("FSSIZE", u64at(b, 40).saturating_mul(sector));
    s.id(format!("{:016X}", u64at(b, 72)));
    Ok(Some(s))
}

/// exFAT keeps its label in an entry of the root directory.
fn exfat(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Option<Signature>> {
    if &b[3..11] != b"EXFAT   " || !(9..=12).contains(&b[108]) || b[109] > 25 - b[108] {
        return Ok(None);
    }
    let (sector, cluster) = (1u64 << b[108], 1u64 << (b[108] + b[109]));
    let (table, heap) = (u64::from(u32at(b, 80)), u64::from(u32at(b, 88)));
    let mut s = signature("exfat", 3, &b[3..11]);
    let mut at = u32at(b, 96);
    // The label comes first or nearly so. The table may lead in a circle.
    const LOOK: u64 = 1 << 20;
    let mut left = (LOOK / cluster).max(1);
    'root: while (2..0xffff_fff7).contains(&at) && left > 0 {
        let start = heap * sector + u64::from(at - 2) * cluster;
        for part in 0..cluster.min(LOOK) / 512 {
            let Some(entries) = read(f, size, start + part * 512, 512)? else {
                break 'root;
            };
            for entry in entries.chunks_exact(32) {
                match entry[0] {
                    0 => break 'root,
                    0x83 => {
                        let count = usize::from(entry[1]).min(11);
                        s.tag("LABEL", wide(&entry[2..2 + 2 * count]));
                        break 'root;
                    }
                    _ => {}
                }
            }
        }
        let Some(next) = read(f, size, table * sector + u64::from(at) * 4, 4)? else {
            break;
        };
        at = u32at(&next, 0);
        left -= 1;
    }
    let id = u32at(b, 100);
    s.id(format!("{:04X}-{:04X}", id >> 16, id & 0xffff));
    s.version(format!("{}.{}", b[105], b[104]));
    s.number("FSBLOCKSIZE", sector);
    s.number("BLOCK_SIZE", sector);
    s.number("FSSIZE", u64at(b, 72).saturating_mul(sector));
    // The sum over eleven sectors, but not over the three bytes that change.
    let Some(boot) = read(f, size, 0, 12 * sector as usize)? else {
        return Ok(None);
    };
    let (sum, stored) = boot.split_at(11 * sector as usize);
    let bytes = sum.iter().enumerate();
    let kept = bytes.filter(|(i, _)| !matches!(i, 106 | 107 | 112));
    let sum = kept.fold(0u32, |c, (_, &b)| c.rotate_right(1).wrapping_add(b.into()));
    s.damaged = sum != u32at(stored, 0);
    Ok(Some(s))
}
