//! Which superblock and which descriptors a check goes by. Groups hold copies of
//! both, which stand in for the first ones where those are damaged.
use super::super::layout::*;
use super::super::*;
use super::maps::Blocks;
use super::switch;
use super::{understood, Event};

/// How a volume is read.
#[derive(Clone, Copy, Default)]
pub(in crate::admin) struct Source {
    /// The block of the superblock that was asked for.
    pub asked: Option<usize>,
    /// The only size of blocks to look for.
    pub size: Option<usize>,
    /// Look for copies where the first ones are damaged.
    pub seek: bool,
    /// Go by the copy that a change of all descriptors or of the numbers of inodes left when
    /// it was cut short. All but a check see no volume there.
    pub switched: bool,
}
pub(in crate::admin) struct Loaded {
    pub disk: Disk,
    /// The descriptors of all groups.
    pub table: Vec<u8>,
    /// The group whose copy of the superblock this is.
    pub copy: Option<usize>,
    /// The descriptors are copies, which say little of what is in use.
    pub old: bool,
    /// This is from the copy of a change that was cut short, which gives these inodes other
    /// numbers, or none.
    pub switch: Option<switch::Numbers>,
    /// The superblock in use has no magic number, and is one all the same: the change that
    /// took it out was cut short, and is given up.
    pub given_up: bool,
}
pub(super) const ANY: How = How {
    any: true,
    unchecked: false,
    journal: false,
};

/// A change was cut short, and neither its copy nor a backup says all of the volume.
const LOST: Fault = Fault(
    "The copy of the change that was cut short is damaged, and there is no whole backup",
    1,
);

/// Read the superblock and the descriptors, and say when copies must do.
pub(in crate::admin) fn load(
    f: &mut File,
    source: Source,
    say: &mut dyn FnMut(Event) -> Result<bool>,
) -> Result<Loaded> {
    let mut first = None;
    let mut backups_only = false;
    if source.switched && source.asked.is_none() {
        let lead = switch::pending(f)?;
        if !matches!(lead, switch::Lead::Nowhere) {
            say(Event::Line(
                "A change of the inodes or of the group descriptors was cut short.",
            ))?;
        }
        match lead {
            switch::Lead::Nowhere => {}
            switch::Lead::Copy(loaded) => return Ok(loaded),
            switch::Lead::Old(sb) => {
                say(Event::Line(
                    "The copy that it made is damaged, and the volume stays as it was.",
                ))?;
                let mut disk = Disk::of(sb, ANY)?;
                disk.hold(f)?;
                // What was done by then has to be looked at.
                let state = word(&disk.sb, 58);
                put(&mut disk.sb, 58, state & !1 | 2);
                first = Some(disk);
            }
            switch::Lead::Backups => backups_only = true,
        }
    }
    let given_up = first.is_some();
    let (mut disk, mut copy) = match source.asked {
        Some(block) => asked(f, block, source.size)?,
        None if backups_only => {
            if !source.seek {
                // This is for a check that asks.
                return Err(Disk::open(f, ANY).err().unwrap_or_else(|| LOST.into()));
            }
            let whole = |(disk, _): &(Disk, usize)| switch::has_backups(disk);
            let (disk, g) = found(f, source.size)?.filter(whole).ok_or(LOST)?;
            say(Event::Line(
                "The copy that it made is damaged, and a backup takes its place.",
            ))?;
            (disk, Some(g))
        }
        None => match first.map_or_else(|| Disk::open(f, ANY), Ok) {
            Ok(disk) => (disk, None),
            Err(e) => {
                let damaged = Fault::of(&e).filter(|fault| fault.is_damage() && source.seek);
                let Some(fault) = damaged else {
                    return Err(e);
                };
                say(Event::Line(&format!("ext2fs_open2: {fault}")))?;
                say(Event::Line(
                    "e2fsck: Superblock invalid, trying backup blocks...",
                ))?;
                let (disk, g) = found(f, source.size)?.ok_or(e)?;
                (disk, Some(g))
            }
        },
    };
    let mut table = descriptors(f, &disk, copy);
    let mut old = copy.is_some();
    let flaw = match &table {
        Ok(table) => flaw(&disk, table),
        // The image ends before them.
        Err(_) => None,
    };
    if let Some(what) = flaw.filter(|_| source.seek || copy.is_some()) {
        let others = (0..disk.count).filter(|&g| disk.backup(g) && Some(g) != copy);
        for g in others.filter(|&g| g > 0 || copy.is_some()) {
            if !is_alike(f, &disk, g) {
                continue;
            }
            let Ok(other) = descriptors(f, &disk, Some(g)) else {
                continue;
            };
            if self::flaw(&disk, &other).is_none() {
                say(Event::Line(&format!(
                    "ext2fs_check_desc: Corrupt group descriptor: bad block for {what}"
                )))?;
                say(Event::Line(
                    "e2fsck: Group descriptors look bad... trying backup blocks...",
                ))?;
                (table, old) = (Ok(other), true);
                break;
            }
        }
        // The superblock may be what is wrong, such as how many blocks it reserves.
        if !old && source.seek && source.asked.is_none() {
            if let Some((backup, g)) = found(f, source.size)? {
                let other = descriptors(f, &backup, Some(g));
                let other = other
                    .ok()
                    .filter(|other| self::flaw(&backup, other).is_none());
                if let Some(other) = other {
                    say(Event::Line(&format!(
                        "ext2fs_check_desc: Corrupt group descriptor: bad block for {what}"
                    )))?;
                    say(Event::Line(
                        "e2fsck: Group descriptors look bad... trying backup blocks...",
                    ))?;
                    (disk, copy, table, old) = (backup, Some(g), Ok(other), true);
                }
            }
        }
    }
    let mut loaded = Loaded {
        disk,
        table: table?,
        copy,
        old,
        switch: None,
        given_up,
    };
    if old {
        loaded.renew(f);
    }
    Ok(loaded)
}
/// Read the superblock that somebody named. Without a size of blocks, each is
/// tried.
fn asked(f: &mut File, block: usize, size: Option<usize>) -> Result<(Disk, Option<usize>)> {
    if block == 0 {
        return Ok((Disk::open(f, ANY)?, None));
    }
    let sizes = match size {
        Some(size) => size..=size,
        None => 1024..=1 << 16,
    };
    let mut failure = None;
    for size in (10..63).map(|i| 1 << i).filter(|size| sizes.contains(size)) {
        match copy_at(f, block, size) {
            Ok(found) => return Ok(found),
            Err(e) => failure = Some(e),
        }
    }
    Err(failure.unwrap_or_else(bad))
}
/// The superblock in a block, if it belongs there.
fn copy_at(f: &mut File, block: usize, size: usize) -> Result<(Disk, Option<usize>)> {
    let at = block.checked_mul(size).ok_or_else(bad)?;
    if at == 1024 {
        let disk = Disk::open(f, ANY)?;
        if disk.size != size {
            return Err(UNEXPECTED.into());
        }
        return Ok((disk, None));
    }
    let mut disk = Disk::of(read(f, at, 1024)?, ANY)?;
    if disk.size != size {
        return Err(UNEXPECTED.into());
    }
    let g = block.saturating_sub(disk.first) / disk.per;
    if g == 0 || g >= disk.count || disk.copies(g).superblock != Some(block) {
        return Err(CORRUPT.into());
    }
    // A copy says which group it is in. An image of another volume inside of this
    // one can have a superblock at any place, and that one says something else.
    // Linux may leave 0 in a group that it added.
    let said = word(&disk.sb, 90);
    let known = said == 0 && read(f, 1024 + 104, 16)? == disk.sb[104..120];
    if long(&disk.sb, 76) > 0 && said != g & 0xffff && said != g.min(0xffff) && !known {
        return Err(CORRUPT.into());
    }
    disk.hold(f)?;
    // What it says of the state of the volume is as old as it is.
    put(&mut disk.sb, 90, 0);
    let state = word(&disk.sb, 58) & !1;
    put(&mut disk.sb, 58, state);
    Ok((disk, Some(g)))
}
/// The seed of the hashes of names that the first copy of the superblock keeps.
pub(super) fn copied_seed(f: &mut File, disk: &Disk) -> Option<Vec<u8>> {
    let at = (1..disk.count).find_map(|g| disk.copies(g).superblock)?;
    let (copy, _) = copy_at(f, at, disk.size).ok()?;
    Some(copy.sb[0xec..0xfc].to_vec())
}
/// Look for a copy of the superblock where mke2fs(8) puts them. What was on the
/// device before the volume was made can hold some as well, so that the one that
/// fits best counts: it has the UUID that the first superblock still says, it is
/// the last that was made, or more of them agree.
fn found(f: &mut File, asked: Option<usize>) -> Result<Option<(Disk, usize)>> {
    let sb = read(f, 1024, 1024)?;
    let mut shapes: Vec<_> = (0..7).map(|log| (1024 << log, 8192 << log)).collect();
    // A group can have fewer blocks, which the first superblock may still say.
    let (log, per) = (long(&sb, 24), long(&sb, 32));
    if log < 7 && per > 0 && per <= 8192 << log {
        shapes.insert(0, (1024 << log, per));
    }
    shapes.retain(|&(size, _)| asked.is_none_or(|asked| asked == size));
    let made = |sb: &[u8]| long(sb, 0x108);
    let mut copies = Vec::new();
    for (size, per) in shapes {
        for g in [1, 3, 5, 7, 9, 25, 27, 49] {
            let Ok((disk, Some(g))) = copy_at(f, usize::from(size == 1024) + g * per, size) else {
                continue;
            };
            let same = disk.sb[104..120] == sb[104..120];
            // The first superblock can say that it belongs to another volume, which has a
            // size of its own. Where only the UUID and the time differ, they are damaged.
            let sizes = [0, 4, 24, 32, 40].map(|at| long(&disk.sb, at) == long(&sb, at));
            let strange = word(&sb, 56) == 0xef53
                && !same
                && made(&disk.sb) != made(&sb)
                && sizes.contains(&false);
            if understood(&disk.sb).is_ok() && !strange {
                copies.push((same, disk, g));
            }
        }
    }
    let agree = |disk: &Disk| {
        let same = |other: &&(bool, Disk, usize)| {
            other.1.sb[104..120] == disk.sb[104..120] && other.1.blocks == disk.blocks
        };
        copies.iter().filter(same).count()
    };
    let ranks = copies.iter().enumerate().map(|(i, (same, disk, _))| {
        let rank = (*same, made(&disk.sb), agree(disk));
        (rank, std::cmp::Reverse(i))
    });
    let best = ranks.max().map(|(_, i)| i.0);
    Ok(best
        .map(|i| copies.swap_remove(i))
        .map(|(_, disk, g)| (disk, g)))
}
/// The descriptors of all groups, or the copies of them that a group holds. Those
/// that follow each other are read at once.
pub(super) fn descriptors(f: &mut File, disk: &Disk, copy: Option<usize>) -> Result<Vec<u8>> {
    let each = disk.size / disk.desc;
    let moved = |g: usize| {
        let at = disk.descriptor_offset(g);
        match copy {
            Some(copy) if !disk.copies(g - g % each).single => {
                at + (disk.start(copy) - disk.start(0)) * disk.size
            }
            // Those of a meta group are in three of its own groups.
            Some(_) if (g - g % each) + 1 < disk.count => {
                let next = g - g % each + 1;
                let first = disk.copies(next).descriptors.map_or(0, |(first, _)| first);
                first * disk.size + g % each * disk.desc
            }
            _ => at,
        }
    };
    let mut table = Vec::new();
    let mut g = 0;
    while g < disk.count {
        let at = moved(g);
        let mut end = (g + each).min(disk.count);
        while end < disk.count && moved(end) == at + (end - g) * disk.desc {
            end = (end + each).min(disk.count);
        }
        table.extend(read(f, at, (end - g) * disk.desc)?);
        g = end;
    }
    Ok(table)
}
/// The blocks for the superblock, the descriptors, and their copies.
pub(super) fn needs(disk: &Disk) -> Blocks {
    // Several of them can lie in one cluster.
    let mut used = Blocks::new(disk.first, disk.per, disk.count, 1);
    for g in 0..disk.count {
        let copies = disk.copies(g);
        let span = disk.span(g);
        let (first, count) = copies.descriptors.unwrap_or((span.start, 0));
        let start = copies.superblock.unwrap_or(first);
        let end = (first + count + copies.reserved).min(span.end);
        if start < end {
            used.claim(start, end - start, |_| {});
        }
    }
    used
}
/// What descriptors place outside of the volume, or over something else that the
/// volume needs.
pub(super) fn flaw(disk: &Disk, table: &[u8]) -> Option<&'static str> {
    let mut used = needs(disk);
    for (g, bytes) in table.chunks_exact(disk.desc).enumerate() {
        let group = disk.described(g, bytes);
        for (what, at, count) in [
            ("block bitmap", group.block_map, 1),
            ("inode bitmap", group.inode_map, 1),
            ("inode table", group.table, disk.table),
        ] {
            let mut free = disk.places(g, at, count);
            if free {
                used.claim(at, count, |_| free = false);
            }
            if !free {
                return Some(what);
            }
        }
    }
    None
}
/// Whether the inodes of a group that were never used hold what was on the device
/// before the volume.
fn is_stale(f: &mut File, disk: &Disk, group: &Group) -> bool {
    let len = group.unused.min(disk.ipg) * disk.inode_bytes();
    let end = group.table * disk.size + disk.ipg * disk.inode_bytes();
    (0..len).step_by(1 << 20).any(|at| {
        let table = read(f, end - len + at, (len - at).min(1 << 20));
        table.is_ok_and(|table| table.iter().any(|&b| b != 0))
    })
}
/// How many copies of the descriptors are compared where two of them differ.
const VOTES: usize = 8;

/// The descriptor of a group that counts, where the first one and the copy that
/// stands in for it differ, or one of them is damaged. With checksums that is a
/// sound one, and first of all the first. Without them, it is the one whose places
/// most say. If nothing tells, it is the first as it is, which the check looks at.
fn chosen(disk: &Disk, g: usize, now: Option<&[u8]>, old: &[u8], others: &[Vec<u8>]) -> Vec<u8> {
    let len = disk.desc;
    let all = || {
        let others = others.iter().filter_map(|t| t.get(g * len..(g + 1) * len));
        now.into_iter().chain([old]).chain(others)
    };
    let sound = |d: &&[u8]| is_sound(disk, g, d);
    if disk.group_sum(g, old).is_some() {
        return all().find(sound).or(now).unwrap_or(old).to_vec();
    }
    // What stands in is one of the others.
    let votes = |at| {
        let others = others.iter().filter_map(|t| t.get(g * len..(g + 1) * len));
        let all = now.into_iter().chain(others).filter(sound);
        all.filter(|d| places(disk, g, d) == at).count()
    };
    let most = all().filter(sound).map(|d| votes(places(disk, g, d))).max();
    let mut best = all()
        .filter(sound)
        .filter(|d| Some(votes(places(disk, g, d))) == most);
    let Some(first) = best.next() else {
        return now.unwrap_or(old).to_vec();
    };
    if best.all(|d| places(disk, g, d) == places(disk, g, first)) {
        first
    } else {
        now.unwrap_or(old)
    }
    .to_vec()
}
/// The bitmaps and the inodes that a descriptor leads to.
fn places(disk: &Disk, g: usize, d: &[u8]) -> (usize, usize, usize) {
    let group = disk.described(g, d);
    (group.block_map, group.inode_map, group.table)
}
/// Whether a descriptor has no wrong checksum, and leads to where it can.
pub(super) fn is_sound(disk: &Disk, g: usize, d: &[u8]) -> bool {
    let group = disk.described(g, d);
    group.expected.is_none_or(|sum| sum == group.sum)
        && disk.places(g, group.block_map, 1)
        && disk.places(g, group.inode_map, 1)
        && disk.places(g, group.table, disk.table)
}
/// Whether the first descriptors can belong to a copy of the superblock. While inodes or
/// descriptors get another size, those in use are of the old one, or of both.
fn fits_first(f: &mut File, disk: &Disk) -> bool {
    let Ok(sb) = read(f, 1024, 1024) else {
        return false;
    };
    !switch::is_marked(&sb) && (word(&sb, 56) != 0xef53 || shape(&sb) == shape(&disk.sb))
}
/// What says how descriptors and inodes are read.
fn shape(sb: &[u8]) -> (usize, usize, bool, usize) {
    let wide = long(sb, 96) & WIDE != 0;
    (
        long(sb, 76),
        word(sb, 88),
        wide,
        word(sb, 254) * usize::from(wide),
    )
}
/// Whether the backups of a group are of the same form as a volume. While that changes, some
/// are of the old one and some of the new one, and those that are written have no magic number.
pub(super) fn is_alike(f: &mut File, disk: &Disk, g: usize) -> bool {
    let first = read(f, 1024, 1024);
    if g == 0 || !first.is_ok_and(|sb| switch::is_marked(&sb)) {
        return true;
    }
    let at = disk.copies(g).superblock.unwrap_or(0) * disk.size;
    let sb = read(f, at, 1024).unwrap_or_default();
    !sb.is_empty() && word(&sb, 56) == 0xef53 && shape(&sb) == shape(&disk.sb)
}
impl Loaded {
    /// Copies of descriptors are from the time when the volume was made. What the
    /// first ones say of the use of a group counts if they are sound. A copy can be
    /// damaged as well, and gets no new checksum then.
    fn renew(&mut self, f: &mut File) {
        let (disk, len) = (&self.disk, self.disk.desc);
        let first = if fits_first(f, disk) {
            descriptors(f, disk, None).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut others = None;
        for g in 0..disk.count {
            let place = |d: &Group| (d.block_map, d.inode_map, d.table);
            let old = &mut self.table[g * len..(g + 1) * len];
            let now = first.get(g * len..(g + 1) * len);
            if !is_sound(disk, g, old)
                || now.is_some_and(|now| places(disk, g, now) != places(disk, g, old))
            {
                let others = others.get_or_insert_with(|| {
                    let groups = (1..disk.count).filter(|&g| disk.backup(g));
                    let groups: Vec<_> = groups.filter(|&g| is_alike(f, disk, g)).collect();
                    let groups = groups.into_iter().take(VOTES);
                    groups
                        .filter_map(|g| descriptors(f, disk, Some(g)).ok())
                        .collect::<Vec<_>>()
                });
                // Those of a meta group are read from the same place for each.
                let alone = disk.copies(g - g % (disk.size / len)).single;
                let count = if alone { 1 } else { others.len() };
                let best = chosen(disk, g, now, old, &others[..count.min(others.len())]);
                old.copy_from_slice(&best);
                if !is_sound(disk, g, old) {
                    continue;
                }
            }
            if let Some(now) = now {
                let group = disk.described(g, now);
                if group.says(TABLE_ZEROED) {
                    let flags = word(old, 18) | TABLE_ZEROED;
                    put(old, 18, flags);
                } else if group.expected == Some(group.sum)
                    && place(&group) == place(&disk.described(g, old))
                    && is_stale(f, disk, &group)
                {
                    old.copy_from_slice(now);
                    continue;
                }
            }
            if disk.group_sum(g, old).is_none() {
                continue;
            }
            // All of its bitmaps and inodes are read.
            let flags = word(old, 18) & !(INODES_UNUSED | BLOCKS_UNUSED);
            put(old, 18, flags);
            put(old, 28, 0);
            if len >= 64 {
                put(old, 50, 0);
            }
            if let Some(sum) = disk.group_sum(g, old) {
                put(old, 30, sum);
            }
        }
    }
}
