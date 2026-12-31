//! Volumes that can lie on many disks, and ReFS. The layouts are those of SNIA's "Common RAID
//! Disk Data Format Specification" 1.2, and of "Forensic Analysis of the Resilient File System
//! (ReFS) Version 3.4" by Prade, Gross, and Dewald. That of bcachefs was read off disks that its
//! own program made, with a label, a UUID, and sizes that were known.
use crate::foreign::crc64_high;
use crate::formats::{crc32c, read, u64at, wide};
use crate::{label, signature, u16at, u32at, uuid, Signature};
use std::io::{self, Read, Seek};

/// A device of bcachefs: a superblock after 4 KiB, and a copy that starts 1 MiB before the
/// end, where the size of the device allows that.
pub(crate) fn bcachefs(f: &mut (impl Read + Seek), size: u64) -> io::Result<Vec<Signature>> {
    const MAGIC: [u8; 16] = [
        0xc6, 0x85, 0x73, 0xf6, 0x66, 0xce, 0x90, 0xa9, 0xd9, 0x6a, 0x60, 0xcf, 0x80, 0x3d, 0xf7,
        0xef,
    ];
    const HEAD: usize = 752;
    const MOST: usize = 1 << 20;
    if size < 128 << 10 {
        return Ok(Vec::new());
    }
    let mut found: Vec<Signature> = Vec::new();
    let places = [Some(4096), size.checked_sub(MOST as u64)];
    for at in places.into_iter().flatten() {
        let Some(head) = read(f, size, at, HEAD)? else {
            continue;
        };
        let (device, devices) = (head[122], head[123]);
        let is_here = head[24..40] == MAGIC && u64at(&head, 104).checked_mul(512) == Some(at);
        if !is_here || device >= devices || found.iter().any(|s| s.offset == at + 24) {
            continue;
        }
        // Sections follow, of as many words as the header says.
        let len = HEAD + 8 * u32at(&head, 124) as usize;
        let whole = if len <= MOST {
            read(f, size, at, len)?
        } else {
            None
        };
        let Some(b) = whole else { continue };
        let mut s = signature("bcachefs", at + 24, &MAGIC);
        s.id(uuid(&b[56..], false));
        s.tag("LABEL", label(&b[72..104]));
        let version = u16at(&b, 16);
        s.version(format!("{}.{}", version >> 10, version & 1023));
        let block = u64::from(u16at(&b, 120)) * 512;
        s.number("BLOCK_SIZE", block);
        s.number("FSBLOCKSIZE", block);
        if let Some((own, bytes)) = members(&b[HEAD..], device.into()) {
            s.tag("UUID_SUB", own);
            s.number("FSSIZE", bytes);
        }
        // The kind of the sum is in the flags.
        s.damaged = match b[144] >> 2 {
            1 => !crc32c(!0, &b[16..]) != u32at(&b, 0),
            2 => crc64_high(&b[16..]) != u64at(&b, 0),
            7 => xxh64(&b[16..]) != u64at(&b, 0),
            _ => false,
        };
        found.push(s);
    }
    Ok(found)
}
/// The UUID of one device of a file system of bcachefs, and the bytes that all of them have.
fn members(mut sections: &[u8], device: usize) -> Option<(String, u64)> {
    const ENTRY: usize = 56;
    let mut found = None;
    while let Some(head) = sections.get(..8) {
        let len = 8 * u32at(head, 0) as usize;
        let section = sections.get(..len).filter(|_| len > 0)?;
        sections = &sections[len..];
        // The newer list says how long its entries are. Of two lists the older one counts.
        let entries = match u32at(section, 4) {
            1 => section[8..].chunks_exact(ENTRY),
            11 if len > 16 && found.is_none() => {
                section[16..].chunks_exact(ENTRY.max(u16at(section, 8).into()))
            }
            _ => continue,
        };
        // As many buckets, of as many sectors.
        let bytes = |b: &[u8]| u64at(b, 16).wrapping_mul(u64::from(u16at(b, 26)) * 512);
        let all = entries
            .clone()
            .fold(0u64, |all, b| all.wrapping_add(bytes(b)));
        let own = entries.clone().nth(device);
        found = own.map(|b| (uuid(b, false), all)).or(found);
    }
    found
}

/// XXH64 with the seed 0, by "xxHash fast digest algorithm" (draft-josefsson-xxhash-00), section 4.
fn xxh64(b: &[u8]) -> u64 {
    const A: u64 = 0x9e37_79b1_85eb_ca87;
    const B: u64 = 0xc2b2_ae3d_27d4_eb4f;
    const C: u64 = 0x1656_67b1_9e37_79f9;
    const D: u64 = 0x85eb_ca77_c2b2_ae63;
    const E: u64 = 0x27d4_eb2f_1656_67c5;
    let round = |a: u64, v: u64| {
        let a = a.wrapping_add(v.wrapping_mul(B)).rotate_left(31);
        a.wrapping_mul(A)
    };
    let step =
        |h: u64, turn, by: u64, plus| h.rotate_left(turn).wrapping_mul(by).wrapping_add(plus);
    let (stripes, rest) = b.as_chunks::<32>();
    let mut v = [A.wrapping_add(B), B, 0, A.wrapping_neg()];
    for stripe in stripes {
        v = std::array::from_fn(|i| round(v[i], u64at(stripe, 8 * i)));
    }
    let mut h = E;
    if !stripes.is_empty() {
        let turns = v.iter().zip([1, 7, 12, 18]);
        h = turns.fold(0, |h, (a, n)| h.wrapping_add(a.rotate_left(n)));
        h = v
            .iter()
            .fold(h, |h, &a| (h ^ round(0, a)).wrapping_mul(A).wrapping_add(D));
    }
    h = h.wrapping_add(b.len() as u64);
    let (words, rest) = rest.as_chunks::<8>();
    h = words.iter().fold(h, |h, w| {
        step(h ^ round(0, u64::from_le_bytes(*w)), 27, A, D)
    });
    let (halves, rest) = rest.as_chunks::<4>();
    let half = |w: &[u8; 4]| u64::from(u32::from_le_bytes(*w)).wrapping_mul(A);
    h = halves.iter().fold(h, |h, w| step(h ^ half(w), 23, B, C));
    h = rest
        .iter()
        .fold(h, |h, &b| step(h ^ u64::from(b).wrapping_mul(E), 11, A, 0));
    h = (h ^ h >> 33).wrapping_mul(B);
    h = (h ^ h >> 29).wrapping_mul(C);
    h ^ h >> 32
}

/// A disk of an array in the format of SNIA, which several makers of controllers share: a header
/// in the last block, which leads to another one. "Common RAID Disk Data Format Specification",
/// 5.3, has the checksum of each: the CRC-32 of the block with all bits of the checksum set.
pub(crate) fn ddf(f: &mut (impl Read + Seek), size: u64) -> io::Result<Option<Signature>> {
    const MAGIC: [u8; 4] = [0xde, 0x11, 0xde, 0x11];
    // Nothing the size of a floppy disk is a member of anything.
    if size <= crate::FLOPPY {
        return Ok(None);
    }
    let at = size - 512;
    let Some(anchor) = read(f, size, at, 512)?.filter(|b| b.starts_with(&MAGIC)) else {
        return Ok(None);
    };
    let first = u64::from_be_bytes(anchor[96..104].try_into().unwrap());
    let first = read(f, size, first.saturating_mul(512), 512)?;
    let Some(first) = first.filter(|b| b.starts_with(&MAGIC)) else {
        return Ok(None);
    };
    let fits = |b: &[u8]| {
        let sum = [&b[..4], &[0xff; 4], &b[8..]].concat();
        bu_crc::crc32(0, &sum).to_be_bytes() == b[4..8]
    };
    let mut s = signature("ddf_raid_member", at, &MAGIC);
    s.damaged = !fits(&anchor) || !fits(&first);
    // It begins with the name of the maker, and has numbers of any value behind it.
    s.uuid = String::from_utf8_lossy(&label(&anchor[8..32])).into_owned();
    s.tag("UUID", label(&anchor[8..32]));
    s.tag("VERSION", label(&anchor[32..40]));
    Ok(Some(s))
}

/// A volume that BitLocker encrypts. Microsoft's "Detecting BitLocker" describes the first
/// sector of one of Windows Vista. Those of later versions name the place of their metadata at
/// two other bytes, one for a removable disk. That, and the list with the name of the volume in
/// it, are the answers of blkid to made up volumes.
pub(crate) fn bitlocker(f: &mut (impl Read + Seek), b: &[u8], size: u64) -> io::Result<Option<Signature>> {
    const MARK: &[u8] = b"-FVE-FS-";
    const HEAD: u64 = 112;
    let Some(start) = b.first_chunk::<11>() else {
        return Ok(None);
    };
    let place = match start {
        b"\xeb\x52\x90-FVE-FS-" => return Ok(Some(signature("BitLocker", 0, start))),
        b"\xeb\x58\x90-FVE-FS-" => u64at(b, 0xb0),
        b"\xeb\x58\x90MSWIN4.1" => u64at(b, 0x1b8),
        _ => return Ok(None),
    };
    if place % 512 != 0 {
        return Ok(None);
    }
    let Some(head) = read(f, size, place, 512)?.filter(|b| b.starts_with(MARK)) else {
        return Ok(None);
    };
    let mut s = signature("BitLocker", 0, start);
    s.version(u16at(&head, 10).to_string());
    // Entries follow, each with its length, its kind, and the kind of its value.
    let end = place + 64 + u64::from(u32at(&head, 64));
    let mut at = place + HEAD;
    while at + 8 < end {
        let Some(entry) = read(f, size, at, 8)? else {
            return Ok(None);
        };
        let len = u16at(&entry, 0);
        if len < 8 || at + u64::from(len) > end {
            return Ok(None);
        }
        if (u16at(&entry, 2), u16at(&entry, 4)) == (7, 2) {
            let text = read(f, size, at + 8, usize::from(len) - 8)?;
            s.tag("LABEL", label(&wide(&text.unwrap_or_default())));
            break;
        }
        at += u64::from(len);
    }
    Ok(Some(s))
}

/// A disk of an array of Intel's or Promise's controllers. The name of the maker is in a sector
/// near the end of the disk. The answers of blkid tell which sectors count.
pub(crate) fn makers(f: &mut (impl Read + Seek), size: u64) -> io::Result<Option<Signature>> {
    const INTEL: &[u8] = b"Intel Raid ISM Cfg Sig. ";
    const PROMISE: &[u8] = b"Promise Technology, Inc.";
    const PLACES: [u64; 13] = [63, 255, 256, 16, 399, 591, 675, 735, 911, 974, 991, 951, 3087];
    if size <= crate::FLOPPY {
        return Ok(None);
    }
    let sectors = size / 512;
    let at = |back: u64| sectors.checked_sub(back).map(|at| at * 512);
    if let Some(at) = at(2) {
        if let Some(b) = read(f, size, at, 88)?.filter(|b| b.starts_with(INTEL)) {
            let mut s = signature("isw_raid_member", at, &b[..32]);
            let version = label(&b[INTEL.len()..]);
            s.version(format!("{:>6}", String::from_utf8_lossy(&version)));
            return Ok(Some(s));
        }
    }
    for at in PLACES.into_iter().filter_map(at) {
        if read(f, size, at, PROMISE.len())?.is_some_and(|b| b == PROMISE) {
            return Ok(Some(signature("promise_fasttrack_raid_member", at, PROMISE)));
        }
    }
    Ok(None)
}

/// A disk of Ceph, which starts with a line of text.
pub(crate) fn bluestore(b: &[u8]) -> Option<Signature> {
    const MARK: &[u8] = b"bluestore block device";
    b.starts_with(MARK).then(|| signature("ceph_bluestore", 0, MARK))
}

/// Where the device mapper keeps what has changed since a snapshot.
pub(crate) fn snapshot(b: &[u8]) -> Option<Signature> {
    b.starts_with(b"SnAp").then(|| signature("DM_snapshot_cow", 0, b"SnAp"))
}

/// A disk that Oracle's databases manage. Its name is behind the mark.
pub(crate) fn oracle(b: &[u8]) -> Option<Signature> {
    let mut s = signature("oracleasm", 32, b.get(32..40).filter(|b| b == b"ORCLDISK")?);
    s.tag("LABEL", label(&b[40..64]));
    Some(s)
}

pub(crate) fn reiser4(b: &[u8]) -> Option<Signature> {
    let sb = b.get(65536..65536 + 52)?;
    let block = u64::from(u16at(sb, 18));
    if !sb.starts_with(b"ReIsEr4") || !block.is_power_of_two() || block < 512 {
        return None;
    }
    let mut s = signature("reiser4", 65536, &sb[..7]);
    s.tag("LABEL", label(&sb[36..52]));
    s.id(uuid(&sb[20..], false));
    s.version("4".into());
    s.number("FSBLOCKSIZE", block);
    s.number("BLOCK_SIZE", block);
    Some(s)
}

pub(crate) fn refs(b: &[u8]) -> Option<Signature> {
    const MAGIC: &[u8] = b"\0\0\0ReFS\0";
    b.starts_with(MAGIC).then(|| signature("ReFS", 0, MAGIC))
}
