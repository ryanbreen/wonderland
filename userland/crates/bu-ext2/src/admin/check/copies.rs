//! Which superblock and which descriptors a check goes by. Groups hold copies of
//! both, which stand in for the first ones where those are damaged.
use super::super::layout::*;
use super::super::*;
use super::maps::Blocks;
use super::{understood, Event};

/// How a volume is read.
#[derive(Clone, Copy, Default)]
pub(super) struct Source {
    /// The block of the superblock that was asked for.
    pub asked: Option<usize>,
    /// The only size of blocks to look for.
    pub size: Option<usize>,
    /// Look for copies where the first ones are damaged.
    pub seek: bool,
}
pub(super) struct Loaded {
    pub disk: Disk,
    /// The descriptors of all groups.
    pub table: Vec<u8>,
    /// The group whose copy of the superblock this is.
    pub copy: Option<usize>,
    /// The descriptors are copies, which say little of what is in use.
    pub old: bool,
}
const ANY: How = How {
    any: true,
    unchecked: false,
    journal: false,
};

/// Read the superblock and the descriptors, and say when copies must do.
pub(super) fn load(
    f: &mut File,
    source: Source,
    say: &mut dyn FnMut(Event) -> Result<bool>,
) -> Result<Loaded> {
    let (disk, copy) = match source.asked {
        Some(block) => asked(f, block, source.size)?,
        None => match Disk::open(f, ANY) {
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
    }
    let mut loaded = Loaded {
        disk,
        table: table?,
        copy,
        old,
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
        return Ok((Disk::open(f, ANY)?, None));
    }
    let mut disk = Disk::of(read(f, at, 1024)?, ANY)?;
    let g = block.saturating_sub(disk.first) / disk.per;
    if disk.size != size || g == 0 || g >= disk.count || disk.copies(g).superblock != Some(block) {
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
/// Look for a copy of the superblock where mke2fs(8) puts them.
fn found(f: &mut File, asked: Option<usize>) -> Result<Option<(Disk, usize)>> {
    let sb = read(f, 1024, 1024)?;
    let mut shapes: Vec<_> = (0..7).map(|log| (1024 << log, 8192 << log)).collect();
    // A group can have fewer blocks, which the first superblock may still say.
    let (log, per) = (long(&sb, 24), long(&sb, 32));
    if log < 7 && per > 0 && per <= 8192 << log {
        shapes.insert(0, (1024 << log, per));
    }
    shapes.retain(|&(size, _)| asked.is_none_or(|asked| asked == size));
    for (size, per) in shapes {
        for g in [1, 3, 5, 7, 9, 25, 27, 49] {
            let Ok((disk, Some(g))) = copy_at(f, usize::from(size == 1024) + g * per, size) else {
                continue;
            };
            if understood(&disk.sb).is_ok() {
                return Ok(Some((disk, g)));
            }
        }
    }
    Ok(None)
}
/// The descriptors of all groups, or the copies of them that a group holds. Those
/// that follow each other are read at once.
fn descriptors(f: &mut File, disk: &Disk, copy: Option<usize>) -> Result<Vec<u8>> {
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
/// What descriptors place outside of the volume, or over something else that the
/// volume needs.
fn flaw(disk: &Disk, table: &[u8]) -> Option<&'static str> {
    let mut used = Blocks::new(disk.first, disk.per, disk.count);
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
impl Loaded {
    /// Copies of descriptors are from the time when the volume was made. What the
    /// first ones say of the use of a group counts if they are sound.
    fn renew(&mut self, f: &mut File) {
        let (disk, len) = (&self.disk, self.disk.desc);
        let first = descriptors(f, disk, None).unwrap_or_default();
        for g in 0..disk.count {
            let place = |d: &Group| (d.block_map, d.inode_map, d.table);
            let old = &mut self.table[g * len..(g + 1) * len];
            if let Some(now) = first.get(g * len..(g + 1) * len) {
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
