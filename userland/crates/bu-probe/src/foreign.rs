//! File systems and members of pools that other systems make, or that are made
//! for flash memory and clusters. These layouts are those of published
//! descriptions: Sun's "ZFS On-Disk Specification", ECMA-167 and OSTA's
//! "Universal Disk Format Specification" 2.60, ECMA-119, Apple's "Inside
//! Macintosh: Files", its Technical Note TN1150 on HFS Plus, and its "Apple File
//! System Reference", FreeBSD's fs(5), the kernel's document of romfs, and "XFS
//! Algorithms and Data Structures". The others were read off disks that their
//! own programs made, with a label, a UUID, and sizes that were known.
use crate::formats::{be16, be32, read, u64at};
use crate::{label, many, signature, u16at, u32at, uuid, Signature};
use bu_crc::crc32;
use bu_uuid::Uuid;
use std::io::{self, Read, Seek};

pub(crate) fn find(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Vec<Signature>> {
    let mut found = zfs(f, size)?;
    found.extend(udf(f, size)?);
    // A disc with both says so in one place, and UDF is what it is for.
    if found.iter().all(|s| s.kind != "udf") {
        found.extend(iso(b));
    }
    found.extend(hfs(f, b, size)?);
    found.extend(nilfs(f, size)?);
    found.extend(cramfs(f, b, size)?);
    found.extend(ufs(f, size)?);
    found.extend(drbd(f, size)?);
    found.extend(many::ddf(f, size)?);
    found.extend(many::makers(f, size)?);
    found.extend(many::bcachefs(f, size)?);
    found.extend(many::bitlocker(f, b, size)?);
    let simple = [
        bcache, vdo, ubi, xfs_log, reiserfs, jfs, romfs, minix, gfs2, ocfs2, squashfs, ubifs, bfs,
        apfs, many::refs, many::bluestore, many::snapshot, many::oracle, many::reiser4,
    ];
    found.extend(simple.iter().filter_map(|probe| probe(b)));
    Ok(found)
}

/// A number that a header stores with the lowest byte or the highest first.
pub(crate) fn number(b: &[u8], at: usize, big: bool) -> u32 {
    if big {
        be32(b, at)
    } else {
        u32at(b, at)
    }
}

pub(crate) fn order(big: bool) -> &'static str {
    if big {
        "BIG"
    } else {
        "LITTLE"
    }
}

/// Whether a block can have this size.
fn is_block(size: u64) -> bool {
    size.is_power_of_two() && (512..=1 << 20).contains(&size)
}

impl Signature {
    fn blocks_of(&mut self, size: u64) {
        self.number("FSBLOCKSIZE", size);
        self.number("BLOCK_SIZE", size);
    }
}

/// The pairs of a list in XDR, as (name, type, value). Each pair starts with
/// its length, and a pair without one ends the list.
fn pairs(mut list: &[u8]) -> Vec<(&[u8], u32, &[u8])> {
    let mut found = Vec::new();
    while let Some(len) = list.get(..4).map(|b| be32(b, 0) as usize) {
        let Some(pair) = list.get(..len).filter(|_| len >= 12) else {
            break;
        };
        list = &list[len..];
        let name = be32(pair, 8) as usize;
        let padded = name
            .checked_next_multiple_of(4)
            .and_then(|n| n.checked_add(12));
        // After the name come its type, the number of its values, and these.
        let Some(rest) = padded
            .and_then(|at| pair.get(at..))
            .filter(|r| r.len() >= 8)
        else {
            break;
        };
        found.push((&pair[12..12 + name], be32(rest, 0), &rest[8..]));
    }
    found
}

/// A member of a ZFS pool: four labels of 256 KiB, two at either end, each
/// with a list of names and values after 16 KiB.
fn zfs(f: &mut (impl Read + Seek), size: u64) -> io::Result<Vec<Signature>> {
    const LABEL: u64 = 256 << 10;
    const LIST: usize = 112 << 10;
    let mut found = Vec::new();
    // Nothing smaller than 64 MiB can be a member.
    if size < 64 << 20 {
        return Ok(found);
    }
    let end = size / LABEL * LABEL;
    for at in [0, LABEL, end - 2 * LABEL, end - LABEL] {
        let at = at + (16 << 10);
        // XDR, the byte order, two bytes of nothing, version 0, and flags of 1.
        let is_list = |b: &Vec<u8>| b[..12] == [1, b[1] & 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        if !read(f, size, at, 12)?.is_some_and(|b| is_list(&b)) {
            continue;
        }
        let Some(b) = read(f, size, at, LIST)? else {
            continue;
        };
        let list = pairs(&b[12..]);
        let value = |list: &[(&[u8], u32, &[u8])], name: &str, kind| {
            let pair = list
                .iter()
                .find(|p| p.0 == name.as_bytes() && p.1 == kind)?;
            Some(pair.2.to_vec())
        };
        let long = |list: &[_], name| {
            let value = value(list, name, 8)?;
            Some(u64::from_be_bytes(value.get(..8)?.try_into().ok()?))
        };
        let (Some(version), Some(pool)) = (long(&list, "version"), long(&list, "pool_guid")) else {
            continue;
        };
        let mut s = signature("zfs_member", at, &b[..16]);
        s.version(version.to_string());
        if let Some(text) = value(&list, "name", 9).filter(|v| v.len() >= 4) {
            let len = be32(&text, 0) as usize;
            s.tag("LABEL", text[4..].get(..len).unwrap_or_default());
        }
        s.id(pool.to_string());
        if let Some(guid) = long(&list, "guid") {
            s.number("UUID_SUB", guid);
        }
        let tree = value(&list, "vdev_tree", 19).unwrap_or_default();
        let shift = tree.get(8..).and_then(|tree| long(&pairs(tree), "ashift"));
        if let Some(shift @ 9..=20) = shift {
            s.blocks_of(1 << shift);
        }
        s.tag("ENDIANNESS", order(b[1] == 0));
        found.push(s);
    }
    Ok(found)
}

/// A string of a UDF descriptor: how wide its characters are, these, and in
/// the last byte the length of both.
fn dstring(field: &[u8]) -> Vec<u8> {
    let (&len, text) = field.split_last().unwrap();
    let Some((&width, text)) = text.get(..len.into()).and_then(|t| t.split_first()) else {
        return Vec::new();
    };
    match width {
        8 => text.iter().map(|&c| char::from(c)).collect::<String>(),
        16 => high_first(text),
        _ => String::new(),
    }
    .into_bytes()
}

/// UTF-16 with the high byte of each unit first.
fn high_first(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks_exact(2).map(|c| be16(c, 0)).collect();
    String::from_utf16_lossy(&units)
}

/// UDF: a sequence of volume structures from 32 KiB on that names it, and an
/// anchor that says where the descriptors of the volume are.
fn udf(f: &mut (impl Read + Seek), size: u64) -> io::Result<Option<Signature>> {
    const START: u64 = 32 << 10;
    let mut first = None;
    'steps: for step in [2048, 4096] {
        for n in 0..64 {
            let Some(b) = read(f, size, START + n * step, 6)? else {
                break;
            };
            match &b[1..] {
                b"NSR02" | b"NSR03" => {
                    first = read(f, size, START + 1, 5)?;
                    break 'steps;
                }
                b"BEA01" | b"BOOT2" | b"CD001" | b"CDW02" | b"TEA01" => {}
                _ => break,
            }
        }
    }
    let Some(first) = first else {
        return Ok(None);
    };
    for sector in [512, 1024, 2048, 4096] {
        let last = size / sector;
        for block in [
            Some(256),
            last.checked_sub(257),
            last.checked_sub(1),
            Some(512),
        ] {
            let Some(anchor) = udf_descriptor(f, size, sector, block.unwrap_or(0))? else {
                continue;
            };
            if u16at(&anchor, 0) != 2 {
                continue;
            }
            for extent in [16, 24] {
                let len = u64::from(u32at(&anchor, extent)) / sector;
                let start = u32at(&anchor, extent + 4).into();
                let s = signature("udf", START + 1, &first);
                if let Some(s) = udf_volume(f, size, sector, (start, len.min(256)), s)? {
                    return Ok(Some(s));
                }
            }
        }
    }
    Ok(None)
}

/// A descriptor of UDF with its tag, which says where it is and has a sum.
fn udf_descriptor(
    f: &mut (impl Read + Seek),
    size: u64,
    sector: u64,
    block: u64,
) -> io::Result<Option<Vec<u8>>> {
    let b = read(f, size, block.saturating_mul(sector), 512)?;
    let sum = |b: &[u8]| b[..16].iter().fold(0u8, |sum, &b| sum.wrapping_add(b));
    let whole = |b: &Vec<u8>| sum(b).wrapping_sub(b[4]) == b[4];
    Ok(b.filter(|b| u64::from(u32at(b, 12)) == block && whole(b)))
}

fn udf_volume(
    f: &mut (impl Read + Seek),
    size: u64,
    sector: u64,
    (start, len): (u64, u64),
    mut s: Signature,
) -> io::Result<Option<Signature>> {
    let (mut primary, mut publisher, mut logical) = (None, Vec::new(), None);
    for block in start..start + len {
        let Some(b) = udf_descriptor(f, size, sector, block)? else {
            break;
        };
        match u16at(&b, 0) {
            1 => primary = primary.or(Some(b)),
            4 if b[21..].starts_with(b"*UDF LV Info\0") => publisher = dstring(&b[244..280]),
            6 => logical = logical.or(Some(b)),
            8 => break,
            _ => {}
        }
    }
    let Some(logical) = logical else {
        return Ok(None);
    };
    if let Some(b) = primary {
        s.tag("VOLUME_ID", dstring(&b[24..56]));
        let set = dstring(&b[72..200]);
        s.id(udf_id(&set));
        s.tag("VOLUME_SET_ID", set);
        // The program that wrote it, or else what recorded it.
        let names = [&b[345..368], &b[389..412]].map(|name| {
            let name = label(name);
            name.strip_prefix(b"*").map_or(name.clone(), <[u8]>::to_vec)
        });
        let [application, recorder] = names;
        let name = if application.is_empty() {
            recorder
        } else {
            application
        };
        s.tag("APPLICATION_ID", name);
    }
    s.tag("PUBLISHER_ID", publisher);
    s.tag("LABEL", dstring(&logical[84..212]));
    s.tag("LOGICAL_VOLUME_ID", s.label.clone());
    // The revision of its domain, or a later one that is needed to read or
    // write it, in decimal digits of four bits each.
    let mut revision = u16at(&logical, 240);
    if let Some(b) = udf_descriptor(f, size, sector, u32at(&logical, 436).into())? {
        let at = u64::from(u32at(&b, 72)) * 8 + 80 + 40;
        if u16at(&b, 0) == 9 && at <= 508 {
            let at = at as usize;
            revision = revision.max(u16at(&b, at)).max(u16at(&b, at + 2));
        }
    }
    s.version(format!("{:x}.{:02x}", revision >> 8, revision & 255));
    let block = u32at(&logical, 212).into();
    if !is_block(block) {
        return Ok(None);
    }
    s.blocks_of(block);
    Ok(Some(s))
}

/// ISO 9660: one volume descriptor in each 2 KiB from 32 KiB on, the primary
/// one first. One of Joliet repeats the label in UTF-16.
fn iso(b: &[u8]) -> Option<Signature> {
    const SECTOR: usize = 2048;
    let sector = |n: usize| {
        let b = b.get((16 + n) * SECTOR..)?.get(..SECTOR)?;
        (&b[1..6] == b"CD001").then_some(b)
    };
    let first = sector(0)?;
    let mut s = signature("iso9660", 32769, &first[1..6]);
    s.block = SECTOR as u64;
    s.blocks = u32at(first, 80).into();
    s.blocks_of(s.block);
    s.number("FSSIZE", s.blocks * s.block);
    let names = [
        ("SYSTEM_ID", 8..40),
        ("VOLUME_SET_ID", 190..318),
        ("PUBLISHER_ID", 318..446),
        ("DATA_PREPARER_ID", 446..574),
        ("APPLICATION_ID", 574..702),
    ];
    for (name, at) in names {
        s.tag(name, label(&first[at]));
    }
    let date = &first[813..829];
    if date.iter().all(u8::is_ascii_digit) && date.iter().any(|&c| c != b'0') {
        let mut groups = vec![&date[..4]];
        groups.extend(date[4..].chunks(2));
        s.id(String::from_utf8(groups.join(&b'-')).unwrap());
    }
    let mut name = label(&first[40..72]);
    for b in (1..16).map_while(sector).take_while(|b| b[0] != 255) {
        if b[0] == 2 && matches!(&b[88..91], b"%/@" | b"%/C" | b"%/E") {
            s.version("Joliet Extension".into());
            let wide = high_first(&b[40..72]);
            name = wide.trim_end_matches([' ', '\0']).into();
        }
    }
    s.tag("LABEL", name);
    Some(s)
}

/// The start of the name of a volume set is unique: 16 hexadecimal digits, or
/// eight and four other bytes, or eight bytes.
fn udf_id(set: &[u8]) -> String {
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let digits = |b: &[u8]| match b.iter().all(u8::is_ascii_hexdigit) {
        true => Some(String::from_utf8_lossy(b).to_ascii_lowercase()),
        false => None,
    };
    let Some(eight) = set.get(..8) else {
        return String::new();
    };
    let rest = &set[8..set.len().min(16)];
    match (digits(eight), digits(rest).filter(|_| rest.len() == 8)) {
        (Some(first), Some(second)) => first + &second,
        (Some(first), None) => format!("{first}{:0<8}", hex(&rest[..rest.len().min(4)])),
        (None, _) => hex(eight),
    }
}

/// HFS, and HFS Plus on its own or inside an HFS volume that wraps it.
fn hfs(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Option<Signature>> {
    let Some(head) = b.get(1024..1536) else {
        return Ok(None);
    };
    if matches!(&head[..2], b"H+" | b"HX") {
        return hfs_plus(f, head, 0, size);
    }
    let block = be32(head, 20);
    if &head[..2] != b"BD" || block == 0 || block % 512 != 0 {
        return Ok(None);
    }
    if matches!(&head[124..126], b"H+" | b"HX") {
        let start = u64::from(be16(head, 28)) * 512 + u64::from(be16(head, 126)) * u64::from(block);
        return match read(f, size, start + 1024, 512)? {
            Some(head) if matches!(&head[..2], b"H+" | b"HX") => hfs_plus(f, &head, start, size),
            _ => Ok(None),
        };
    }
    let mut s = signature("hfs", 1024, &head[..2]);
    s.id(hfs_id(&head[116..124]));
    s.tag("LABEL", label(&head[37..][..usize::from(head[36]).min(27)]));
    Ok(Some(s))
}

/// macOS makes a UUID from the 64 bits that identify a volume.
fn hfs_id(id: &[u8]) -> String {
    const VOLUMES: Uuid = Uuid([
        0xb3, 0xe2, 0x0f, 0x39, 0xf2, 0x92, 0x11, 0xd6, 0x97, 0xa4, 0, 0x30, 0x65, 0x43, 0xec, 0xac,
    ]);
    if id.iter().all(|&b| b == 0) {
        return String::new();
    }
    VOLUMES.v3(id).to_string()
}

fn hfs_plus(
    f: &mut (impl Read + Seek),
    head: &[u8],
    start: u64,
    size: u64,
) -> io::Result<Option<Signature>> {
    let block = u64::from(be32(head, 40));
    if !matches!(be16(head, 2), 4 | 5) || !is_block(block) {
        return Ok(None);
    }
    // For one inside another, what says so is the wrapper's.
    let mut s = signature("hfsplus", 1024, if start == 0 { &head[..2] } else { b"BD" });
    s.id(hfs_id(&head[104..112]));
    s.blocks_of(block);
    // The catalog begins with its header, and that names the first leaf. The
    // first record there is the root folder, whose name is the volume's.
    let catalog = |at: u64| {
        let mut at = at;
        for extent in head[288..352].chunks_exact(8) {
            let len = u64::from(be32(extent, 4)) * block;
            if at < len {
                return Some(start + u64::from(be32(extent, 0)) * block + at);
            }
            at -= len;
        }
        None
    };
    let mut part = |at, len| match catalog(at) {
        Some(at) => read(f, size, at, len),
        None => Ok(None),
    };
    let Some(tree) = part(0, 64)?.filter(|b| b[8] == 1) else {
        return Ok(Some(s));
    };
    let leaf = u64::from(be32(&tree, 24)) * u64::from(be16(&tree, 32));
    if let Some(b) = part(leaf, 22 + 510)?.filter(|b| b[8] == 255 && be32(b, 16) == 1) {
        let len = 2 * usize::from(be16(&b, 20)).min(255);
        s.tag("LABEL", high_first(&b[22..22 + len]));
    }
    Ok(Some(s))
}

/// APFS: the superblock of a container, with the sum that every object has.
fn apfs(b: &[u8]) -> Option<Signature> {
    let block = u64::from(u32at(b, 36));
    if &b[32..36] != b"NXSB" || !(4096..=65536).contains(&block) || !is_block(block) {
        return None;
    }
    let mut s = signature("apfs", 32, &b[32..36]);
    s.id(uuid(&b[72..], false));
    s.blocks_of(block);
    const MOD: u64 = 0xffff_ffff;
    let words = b.get(8..block as usize)?.chunks_exact(4);
    let (low, high) = words.fold((0, 0), |(low, high), word| {
        let low = (low + u64::from(u32at(word, 0))) % MOD;
        (low, (high + low) % MOD)
    });
    let first = MOD - (low + high) % MOD;
    let second = MOD - (low + first) % MOD;
    s.damaged = u64at(b, 0) != second << 32 | first;
    Some(s)
}

/// JFS says the sizes of its blocks and those of the disk as numbers and as
/// their logarithms.
fn jfs(b: &[u8]) -> Option<Signature> {
    let sb = b.get(32768..33280)?;
    let agree = |at| u32at(sb, at).checked_shr(u16at(sb, at + 4).into()) == Some(1);
    if &sb[..4] != b"JFS1" || !agree(16) || !agree(24) {
        return None;
    }
    let mut s = signature("jfs", 32768, &sb[..4]);
    s.tag("LABEL", label(&sb[152..168]));
    s.id(uuid(&sb[136..], false));
    s.blocks_of(u32at(sb, 16).into());
    Some(s)
}

/// ReiserFS. Version 3.5 also had its superblock after 8 KiB.
fn reiserfs(b: &[u8]) -> Option<Signature> {
    let versions = [
        (&b"ReIsErFs"[..], "3.5"),
        (b"ReIsEr2Fs", "3.6"),
        (b"ReIsEr3Fs", "JR"),
    ];
    [65536, 8192].into_iter().find_map(|at| {
        let sb = b.get(at..at + 512)?;
        let (magic, version) = versions.iter().find(|v| sb[52..].starts_with(v.0))?;
        let block = u64::from(u16at(sb, 44));
        if at == 8192 && *version != "3.5" || !is_block(block) {
            return None;
        }
        let mut s = signature("reiserfs", at as u64 + 52, magic);
        if *version != "3.5" {
            s.tag("LABEL", label(&sb[100..116]));
            s.id(uuid(&sb[84..], false));
        }
        s.version((*version).into());
        s.blocks_of(block);
        Some(s)
    })
}

/// NILFS2 has a copy of its superblock in the last 4 KiB.
fn nilfs(f: &mut (impl Read + Seek), size: u64) -> io::Result<Vec<Signature>> {
    let mut found = Vec::new();
    let copy = (size / 4096).checked_sub(1).map(|block| block * 4096);
    for at in [Some(1024), copy].into_iter().flatten() {
        let Some(mut sb) = read(f, size, at, 1024)?.filter(|b| u16at(b, 6) == 0x3434) else {
            continue;
        };
        let (len, shift) = (usize::from(u16at(&sb, 8)), u32at(&sb, 20));
        if !(248..=1024).contains(&len) || shift > 6 {
            continue;
        }
        let mut s = signature("nilfs2", at + 6, &sb[6..8]);
        s.tag("LABEL", label(&sb[168..248]));
        s.id(uuid(&sb[152..], false));
        s.version(u32at(&sb, 0).to_string());
        s.blocks_of(1024 << shift);
        let sum = u32at(&sb, 16);
        sb[16..20].fill(0);
        s.damaged = !crc32(!u32at(&sb, 12), &sb[..len]) != sum;
        found.push(s);
    }
    Ok(found)
}

/// A device of bcache: 1 or 4 is one with data, 0 or 3 is a cache.
fn bcache(b: &[u8]) -> Option<Signature> {
    const MAGIC: [u8; 16] = [
        0xc6, 0x85, 0x73, 0xf6, 0x4e, 0x1a, 0x45, 0xca, 0x82, 0x65, 0xf5, 0x7f, 0x48, 0xba, 0x6d,
        0x81,
    ];
    let sb = b.get(4096..8192)?;
    if sb[24..40] != MAGIC || u64at(sb, 8) != 8 {
        return None;
    }
    let mut s = signature("bcache", 4096 + 24, &sb[24..40]);
    s.version(u64at(sb, 16).to_string());
    s.id(uuid(&sb[40..], false));
    s.number("BLOCK_SIZE", u64::from(u16at(sb, 192)) * 512);
    // The sum is over the header and as many numbers as it says follow.
    let end = 208 + 8 * usize::from(u16at(sb, 206));
    s.damaged = sb.get(8..end).is_none_or(|b| crc64_high(b) != u64at(sb, 0));
    Some(s)
}

/// The CRC-64 of ECMA-182 with the highest bit first, inverted at both ends.
pub(crate) fn crc64_high(bytes: &[u8]) -> u64 {
    let step = |c: u64, &b: &u8| {
        (0..8).fold(c ^ u64::from(b) << 56, |c, _| {
            c << 1
                ^ if c >> 63 == 1 {
                    0x42f0_e1eb_a9ea_3693
                } else {
                    0
                }
        })
    };
    !bytes.iter().fold(!0, step)
}

/// OCFS2 keeps its superblock in its third block, whatever the size of one.
fn ocfs2(b: &[u8]) -> Option<Signature> {
    (9..=12).find_map(|bits| {
        let at = 2 << bits;
        let sb = b.get(at..at + 512)?;
        if &sb[..8] != b"OCFSV2\0\0" || u32at(sb, 248) != bits {
            return None;
        }
        let mut s = signature("ocfs2", at as u64, &sb[..6]);
        s.tag("LABEL", label(&sb[272..336]));
        s.id(uuid(&sb[336..], false));
        s.version(format!("{}.{}", u16at(sb, 192), u16at(sb, 194)));
        s.blocks_of(1 << bits);
        Some(s)
    })
}

/// GFS2, whose label is the name of its table of locks.
fn gfs2(b: &[u8]) -> Option<Signature> {
    let sb = b.get(65536..66048)?;
    let block = u64::from(be32(sb, 36));
    let formats = [be32(sb, 24) / 100, be32(sb, 28) / 100];
    if be32(sb, 0) != 0x0116_1970 || be32(sb, 4) != 1 || formats != [18, 19] || !is_block(block) {
        return None;
    }
    let mut s = signature("gfs2", 65536, &sb[..4]);
    s.tag("LABEL", label(&sb[160..224]));
    s.id(uuid(&sb[256..], false));
    s.version("1".into());
    s.blocks_of(block);
    Some(s)
}

/// UFS1 and UFS2, with the superblock at one of the places of fs(5).
fn ufs(f: &mut (impl Read + Seek), size: u64) -> io::Result<Option<Signature>> {
    for at in [8192, 65536, 262_144, 0] {
        let Some(sb) = read(f, size, at, 1376)? else {
            continue;
        };
        let magic = [false, true].map(|big| (big, number(&sb, 1372, big)));
        let is_known = |m: &(bool, u32)| matches!(m.1, 0x01_1954 | 0x1954_0119);
        let Some((big, magic)) = magic.into_iter().find(is_known) else {
            continue;
        };
        let fragment = u64::from(number(&sb, 52, big));
        if !is_block(fragment) {
            continue;
        }
        let second = magic == 0x1954_0119;
        let mut s = signature("ufs", at + 1372, &sb[1372..1376]);
        s.version(if second { "2" } else { "1" }.into());
        if second {
            s.tag("LABEL", label(&sb[680..712]));
        }
        let id = [number(&sb, 144, big), number(&sb, 148, big)];
        if id != [0, 0] {
            s.id(format!("{:08x}{:08x}", id[0], id[1]));
        }
        s.blocks_of(fragment);
        s.tag("ENDIANNESS", order(big));
        return Ok(Some(s));
    }
    Ok(None)
}

/// The MINIX file system. Its first two versions have a number for each length
/// of names, and the third has one of its own in another place.
fn minix(b: &[u8]) -> Option<Signature> {
    let sb = b.get(1024..1056)?;
    let word = |at, big| if big { be16(sb, at) } else { u16at(sb, at) };
    let old = [false, true].into_iter().find_map(|big| {
        let version = match word(16, big) {
            0x137f | 0x138f => "1",
            0x2468 | 0x2478 => "2",
            _ => return None,
        };
        let whole = [0, 4, 6].iter().all(|&at| word(at, big) > 0);
        whole.then_some((version, big, 16, 1024))
    });
    let new = || {
        let is = &sb[24..26] == b"ZM" && u32at(sb, 0) > 0;
        is.then(|| ("3", false, 24, u16at(sb, 28)))
    };
    let (version, big, at, block) = old.or_else(new)?;
    if !is_block(block.into()) {
        return None;
    }
    let mut s = signature("minix", 1024 + at as u64, &sb[at..at + 2]);
    s.block = block.into();
    s.version(version.into());
    s.blocks_of(block.into());
    s.tag("ENDIANNESS", order(big));
    Some(s)
}

/// Cramfs, which has a sum over all of it since its second version.
fn cramfs(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Option<Signature>> {
    let big = match number(b, 0, false) {
        0x28cd_3d45 => false,
        0x453d_cd28 => true,
        _ => return Ok(None),
    };
    if &b[16..32] != b"Compressed ROMFS" {
        return Ok(None);
    }
    let (len, second) = (u64::from(number(b, 4, big)), number(b, 8, big) & 1 == 1);
    let mut s = signature("cramfs", 0, &b[..4]);
    s.tag("LABEL", label(&b[48..64]));
    s.number("FSSIZE", len);
    s.version(if second { "2" } else { "1" }.into());
    s.tag("ENDIANNESS", order(big));
    if second {
        let mut sum = crc32(crc32(0, &b[..32]), &[0; 4]);
        let mut at = 36;
        while at < len {
            let part = (len - at).min(1 << 16);
            let Some(part) = read(f, size, at, part as usize)? else {
                break;
            };
            sum = crc32(sum, &part);
            at += part.len() as u64;
        }
        s.damaged = at != len || sum != number(b, 32, big);
    }
    Ok(Some(s))
}

/// Romfs. The words of its first 512 bytes, or of all when it is smaller,
/// add up to nothing.
fn romfs(b: &[u8]) -> Option<Signature> {
    if !b.starts_with(b"-rom1fs-") {
        return None;
    }
    let len = be32(b, 8);
    let words = b.get(..len.min(512) as usize)?.chunks_exact(4);
    let sum = words.fold(0u32, |sum, word| sum.wrapping_add(be32(word, 0)));
    let mut s = signature("romfs", 0, &b[..8]);
    s.tag("LABEL", label(&b[16..512]));
    s.number("FSBLOCKSIZE", 1024);
    s.number("FSSIZE", len.into());
    s.number("BLOCK_SIZE", 1024);
    s.damaged = sum != 0 || len < 32;
    Some(s)
}

/// SquashFS before version 4 was also written with the highest byte first.
fn squashfs(b: &[u8]) -> Option<Signature> {
    let (major, minor) = (be16(b, 28), be16(b, 30));
    if !b.starts_with(b"sqsh") || major > 3 {
        return None;
    }
    let mut s = signature("squashfs3", 0, &b[..4]);
    s.version(format!("{major}.{minor}"));
    s.blocks_of(1024);
    s.tag("ENDIANNESS", "BIG");
    Some(s)
}

/// The boot file system of SCO UnixWare. Its header has nothing else that
/// names it, but what it says of its data has to fit.
fn bfs(b: &[u8]) -> Option<Signature> {
    let is = u32at(b, 0) == 0x1bad_face && u32at(b, 4) >= 512 && u32at(b, 4) <= u32at(b, 8);
    is.then(|| signature("bfs", 0, &b[..4]))
}

/// The header of an erase block of UBI. Its image number is what identifies
/// the volumes.
fn ubi(b: &[u8]) -> Option<Signature> {
    if !b.starts_with(b"UBI#\x01") {
        return None;
    }
    let mut s = signature("ubi", 0, &b[..4]);
    s.version("1".into());
    s.id(be32(b, 24).to_string());
    s.damaged = !crc32(0, &b[..60]) != be32(b, 60);
    Some(s)
}

/// The superblock of UBIFS, which is a node as every other.
fn ubifs(b: &[u8]) -> Option<Signature> {
    if u32at(b, 0) != 0x0610_1831 || b[20] != 6 {
        return None;
    }
    let mut s = signature("ubifs", 0, &b[..4]);
    s.id(uuid(&b[108..], false));
    s.version(format!("w{}r{}", u32at(b, 80), u32at(b, 124)));
    s.number("FSSIZE", u64::from(u32at(b, 36)) * u64::from(u32at(b, 40)));
    let node = b.get(8..u32at(b, 16) as usize);
    s.damaged = node.is_none_or(|node| !crc32(0, node) != u32at(b, 4));
    Some(s)
}

/// The log of an XFS that keeps it on a device of its own. A record starts
/// it, and names the file system.
fn xfs_log(b: &[u8]) -> Option<Signature> {
    if be32(b, 0) != 0xfeed_babe || !matches!(be32(b, 8), 1 | 2) || !matches!(be32(b, 300), 1..=3) {
        return None;
    }
    let mut s = signature("xfs_external_log", 0, &b[..4]);
    s.tag("LOGUUID", uuid(&b[304..], false));
    Some(s)
}

/// DRBD 9 keeps its own data at the end of the device.
fn drbd(f: &mut (impl Read + Seek), size: u64) -> io::Result<Option<Signature>> {
    let Some(at) = (size / 4096).checked_sub(1).map(|block| block * 4096 + 60) else {
        return Ok(None);
    };
    let magic = read(f, size, at, 4)?.filter(|b| be32(b, 0) == 0x8374_026d);
    Ok(magic.map(|magic| {
        let mut s = signature("drbd", at, &magic);
        s.version("v09".into());
        s
    }))
}

/// A volume of VDO, which stores what is the same once.
fn vdo(b: &[u8]) -> Option<Signature> {
    if !b.starts_with(b"dmvdo001") {
        return None;
    }
    let mut s = signature("vdo", 0, &b[..8]);
    s.id(uuid(&b[40..], false));
    Some(s)
}
