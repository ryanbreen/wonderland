//! Making ext2, ext3, and ext4. What each structure holds comes from the
//! kernel.org ext4 documentation, and where the original puts it from images
//! that Debian 13's mke2fs made: ours are equal to them, byte for byte.
//!
//! A filesystem is laid out in memory first (`Format::plan`), so that one that
//! cannot be made leaves the disk as it was, and written after that.
use super::*;
use crate::crc::{crc32c, group_sum, group_sum_16, inode_sum};
use std::{
    ops::{Range, RangeInclusive},
    path::PathBuf,
};

mod device;
mod erase;
pub(crate) use erase::discard;
mod files;
mod grow;
mod lifetime;
pub(crate) mod quota;
pub(crate) mod source;
mod space;
pub use erase::{erase, Erased};
pub use source::Source;
use space::Space;

/// The bits of the features that change how a filesystem is laid out.
pub mod feature {
    pub const JOURNAL: usize = 1 << 2;
    pub const EXT_ATTR: usize = 1 << 3;
    pub const RESIZE: usize = 1 << 4;
    pub const DIR_INDEX: usize = 1 << 5;
    pub const SPARSE_2: usize = 1 << 9;
    pub const FAST_COMMIT: usize = 1 << 10;
    pub const STABLE_INODES: usize = 1 << 11;
    pub const ORPHAN_FILE: usize = 1 << 12;

    pub const FILETYPE: usize = 1 << 1;
    pub const JOURNAL_DEVICE: usize = 1 << 3;
    pub const META_BG: usize = 1 << 4;
    pub const EXTENTS: usize = 1 << 6;
    pub const WIDE: usize = 1 << 7;
    pub const MMP: usize = 1 << 8;
    pub const FLEX: usize = 1 << 9;
    pub const EA_INODE: usize = 1 << 10;
    pub const SEED: usize = 1 << 13;
    pub const LARGE_DIR: usize = 1 << 14;
    pub const ENCRYPT: usize = 1 << 16;
    pub const INLINE: usize = 1 << 15;
    pub const CASEFOLD: usize = 1 << 17;

    pub const SPARSE: usize = 1;
    pub const LARGE_FILE: usize = 1 << 1;
    pub const HUGE_FILE: usize = 1 << 3;
    pub const GROUP_SUMS: usize = 1 << 4;
    pub const DIR_NLINK: usize = 1 << 5;
    pub const EXTRA_ISIZE: usize = 1 << 6;
    pub const QUOTA: usize = 1 << 8;
    pub const CLUSTERS: usize = 1 << 9;
    pub const METADATA_SUMS: usize = 1 << 10;
    pub const PROJECT: usize = 1 << 13;
    pub const VERITY: usize = 1 << 15;
}
use feature::*;

const ROOT: usize = 2;
const RESIZE_INODE: usize = 7;
const JOURNAL_INODE: usize = 8;
const LOST_FOUND: usize = 11;
const ORPHANS: usize = 12;
/// Flags of a group: no inode, or no block, of it was ever used, and its inode
/// table holds zeros.
const INODES_UNUSED: usize = 1;
const BLOCKS_UNUSED: usize = 2;
const TABLE_ZEROED: usize = 4;
/// Blocks of an extent at most, and the flag of an inode that has them.
const EXTENT: usize = 32768;
const EXTENTS_FLAG: usize = 0x80000;

/// The settings of a new filesystem.
#[derive(Clone)]
pub struct Format<'a> {
    /// Bytes of a block, and of an inode.
    pub size: usize,
    pub inode: usize,
    pub blocks: usize,
    /// Blocks of a cluster, which are in use together.
    pub cluster: usize,
    /// The number of inodes, or else one for every `ratio` bytes.
    pub count: Option<usize>,
    pub ratio: usize,
    /// Clusters of a group, and groups that keep their tables together.
    pub per: Option<usize>,
    pub flex: usize,
    /// Whether the tables of all groups go to the start of the disk.
    pub packed: bool,
    /// Copies of the superblock that sparse_super2 keeps, up to two.
    pub copies: usize,
    /// The three words of features.
    pub compat: usize,
    pub incompat: usize,
    pub restrict: usize,
    /// What the kernel does on an error, and the system that made this.
    pub errors: usize,
    pub creator: usize,
    /// Where it was last mounted, and how to mount it.
    pub mounted: &'a [u8],
    pub options: usize,
    pub percent: f64,
    pub label: &'a [u8],
    pub uuid: Uuid,
    /// The seed and the algorithm of directory hashes.
    pub seed: Uuid,
    pub hash: usize,
    pub time: usize,
    /// No file from elsewhere gets a later time.
    pub latest: Option<usize>,
    /// Blocks of the journal and of the file of orphans, unless the usual.
    pub journal: Option<usize>,
    /// The block to begin the journal at, or behind it if that is in use.
    pub from: Option<usize>,
    /// The UUID and the number of the device that has the journal, if this one has none.
    pub apart: Option<([u8; 16], usize)>,
    pub orphans: Option<usize>,
    /// Blocks that the journal gets for fast commits, unless the usual.
    pub fast: Option<usize>,
    /// The encoding of names whose case does not count, and its flags.
    pub encoding: (usize, usize),
    /// Whether the files of quota count users, groups, and projects.
    pub quotas: [bool; 3],
    /// How many seconds pass between the signs of life of a host that has it mounted,
    /// if not five, and the names of this host and of the disk.
    pub interval: Option<usize>,
    pub host: Vec<u8>,
    pub disk: Vec<u8>,
    /// Blocks that it can grow to while it is mounted.
    pub growth: Option<usize>,
    pub stride: usize,
    pub stripe: usize,
    pub owner: (u32, u32),
    pub permissions: usize,
    pub test: bool,
    /// Whether to check it after 180 days, or after a number of mounts that
    /// the identifier gives, so that not all are due at once.
    pub checks: bool,
    /// Damaged blocks, which no file gets, in their order.
    pub damaged: Vec<usize>,
    /// Write the superblocks and the descriptors alone, for a check to find what is there.
    pub only: bool,
    /// Leave the inode tables, or the journal, to be cleared by the kernel.
    pub lazy_tables: bool,
    pub lazy_journal: bool,
}
/// The first ext2, without a feature but the types in directories.
impl Default for Format<'_> {
    fn default() -> Self {
        Self {
            size: 1024,
            inode: 128,
            blocks: 0,
            cluster: 1,
            count: None,
            ratio: 16384,
            per: None,
            flex: 16,
            packed: false,
            copies: 2,
            compat: 0,
            incompat: FILETYPE,
            restrict: 0,
            errors: 1,
            creator: 0,
            mounted: b"",
            options: 0,
            percent: 5.,
            label: b"",
            uuid: Uuid([0; 16]),
            seed: Uuid([0; 16]),
            hash: 0,
            time: 0,
            latest: None,
            journal: None,
            from: None,
            apart: None,
            orphans: None,
            fast: None,
            encoding: (0, 0),
            quotas: [true, true, false],
            interval: None,
            host: Vec::new(),
            disk: Vec::new(),
            growth: None,
            stride: 0,
            stripe: 0,
            owner: (0, 0),
            permissions: 0o755,
            test: false,
            checks: false,
            damaged: Vec::new(),
            only: false,
            lazy_tables: true,
            lazy_journal: false,
        }
    }
}

/// What a new filesystem has, to be told.
pub struct Stats {
    pub blocks: usize,
    pub inodes: usize,
    pub reserved: usize,
    pub groups: usize,
    pub first: usize,
    pub per: usize,
    /// Blocks of the journal, or 0.
    pub journal: usize,
    /// Whether the journal was left out for want of room.
    pub small: bool,
    /// Whether a journal of a size that somebody asked for takes more than half of the room.
    pub crowded: bool,
    /// Where the copies of the superblock are.
    pub backups: Vec<usize>,
    /// Blocks that it can grow to while it is mounted.
    pub most: Option<usize>,
}

#[derive(Clone, Copy, Default)]
struct Tables {
    blocks: usize,
    inodes: usize,
    table: usize,
}
struct Inode {
    number: usize,
    bytes: Vec<u8>,
}
/// A filesystem that is laid out and can be written.
pub struct Plan<'a> {
    opt: Format<'a>,
    first: usize,
    per: usize,
    groups: usize,
    /// Inodes of a group, and blocks of its table.
    ipg: usize,
    table: usize,
    /// Bytes of a descriptor, blocks of all of them, and those kept for more.
    desc: usize,
    gdt: usize,
    spare: usize,
    reserved: usize,
    space: Space,
    tables: Vec<Tables>,
    inodes: Vec<Inode>,
    /// Contents of single blocks, in the order of their making.
    contents: Vec<(usize, Vec<u8>)>,
    copied: files::Copied,
    journal: Vec<usize>,
    /// The blocks of the quota files, and whether their maps have blocks too.
    quotas: [(Vec<Option<usize>>, bool); 3],
    /// The block that tells whether another host has it mounted.
    sign: usize,
    /// The last inode that is in use.
    last_inode: usize,
    /// Blocks that no file system without files would need.
    overhead: usize,
    written: usize,
    small: bool,
    crowded: bool,
}

/// Where the blocks of a file are: its own, those of its map, and what its
/// inode holds of that.
struct Map {
    blocks: Vec<usize>,
    index: Vec<(usize, Vec<u8>)>,
    body: [u8; 60],
}

/// The sectors of 512 bytes that an inode counts, in two halves.
fn sectors(inode: &[u8]) -> usize {
    long(inode, 28) | word(inode, 116) << 32
}
fn put_sectors(inode: &mut [u8], count: usize) {
    put32(inode, 28, count);
    put(inode, 116, count >> 32);
}

/// Errors of this kind are about the disk, and those of others about the format.
fn too_small() -> Error {
    let text = "Not enough space to build proposed filesystem";
    Error::new(io::ErrorKind::StorageFull, text)
}
fn no_inodes() -> Error {
    let text = "Cannot create filesystem with requested number of inodes";
    Error::new(io::ErrorKind::StorageFull, text)
}
fn no_room(what: &str) -> Error {
    Error::other(format!("not enough space for {what}"))
}

/// How many blocks the journal of a filesystem gets, or none for a small one.
pub(crate) fn journal_blocks(blocks: usize) -> Option<usize> {
    Some(match blocks {
        0..2048 => return None,
        2048..32768 => 1024,
        32768..0x4_0000 => 4096,
        0x4_0000..0x8_0000 => 8192,
        0x8_0000..0x40_0000 => 16384,
        0x40_0000..0x80_0000 => 32768,
        0x80_0000..0x100_0000 => 65536,
        0x100_0000..0x200_0000 => 131_072,
        _ => 262_144,
    })
}
/// How many blocks the file has that lists orphans.
pub(crate) fn orphan_blocks(blocks: usize) -> usize {
    (blocks / 4096).clamp(32, 512)
}

/// Blocks that lost+found has from the start, to need no more in a repair.
fn directory_blocks(size: usize) -> usize {
    match size {
        1024 => 12,
        2048 => 8,
        4096 => 4,
        _ => 2,
    }
}

/// Whether a group keeps a copy of the superblock and the descriptors.
fn has_copy(g: usize, sparse: bool) -> bool {
    let power = |of: usize| {
        let mut n = g;
        while n.is_multiple_of(of) {
            n /= of;
        }
        n == 1
    };
    g < 2 || !sparse || power(3) || power(5) || power(7)
}

impl<'a> Format<'a> {
    /// How long a host waits before it signs again.
    pub fn seconds(&self) -> usize {
        self.interval.unwrap_or(5)
    }
    /// The groups that keep the copies of sparse_super2, of so many.
    fn chosen(&self, groups: usize) -> [usize; 2] {
        match self.copies {
            0 => [0, 0],
            2 if groups > 2 => [1, groups - 1],
            _ => [0, usize::from(groups > 1)],
        }
    }
    fn has_copy(&self, g: usize, groups: usize) -> bool {
        if self.compat & SPARSE_2 != 0 {
            return g == 0 || self.chosen(groups).contains(&g);
        }
        has_copy(g, self.sparse())
    }
    fn sparse(&self) -> bool {
        self.restrict & SPARSE != 0
    }
    fn sums(&self) -> bool {
        self.restrict & METADATA_SUMS != 0
    }
    /// Whether groups have flags and descriptors have checksums.
    fn flags(&self) -> bool {
        self.restrict & (METADATA_SUMS | GROUP_SUMS) != 0
    }
    /// Mounts after which it is due for a check.
    pub fn mounts(&self) -> usize {
        let sum: usize = self.uuid.0.iter().map(|&b| usize::from(b)).sum();
        20 + sum % 20
    }
    /// The state that checksums of metadata start from.
    fn state(&self) -> u32 {
        crc32c(u32::MAX, &self.uuid.0)
    }

    /// Lay the filesystem out.
    pub fn plan(mut self) -> Result<Plan<'a>> {
        let size = self.size;
        if !size.is_power_of_two()
            || !(1024..=65536).contains(&size)
            || !self.inode.is_power_of_two()
            || !(128..=size).contains(&self.inode)
            || !(0.0..=50.0).contains(&self.percent)
            || !self.cluster.is_power_of_two()
            || self.cluster > 1 && self.restrict & CLUSTERS == 0
            || self.cluster > (1 << 28) / size
            || self.incompat & INLINE != 0 && self.inode == 128
        {
            return Err(bad());
        }
        if self.blocks >= 1 << 32 {
            return Err(Error::other(
                "filesystems of 2^32 blocks or more are not supported",
            ));
        }
        if self.incompat & JOURNAL_DEVICE != 0 {
            return self.device();
        }
        let first = self.first();
        let ratio = self.cluster;
        let (desc, mut per) = self.shape();
        if !(per / ratio).is_multiple_of(8) || !(256..=8 * size).contains(&(per / ratio)) {
            return Err(bad());
        }
        let all = self.blocks;
        let keep = (all as f64 * self.percent / 100.) as usize;
        self.blocks -= self.blocks % ratio;
        let all = self.blocks;
        if all <= first {
            return Err(too_small());
        }
        let mut reserved = keep;
        let want = match self.count.unwrap_or(all * size / self.ratio) {
            0 => all / (4096 / size).max(1),
            want => want,
        };
        if want >= 1 << 32 {
            let text = format!("too many inodes ({want}), specify < 2^32 inodes");
            return Err(Error::other(text));
        }
        let inode = self.inode;
        let too_many = || {
            Error::other(format!(
                "inode_size ({}) * inodes_count ({want}) too big for a\n\tfilesystem with {all} \
                 blocks, specify higher inode_ratio (-i)\n\tor lower inode count (-N).\n",
                inode
            ))
        };
        if want * self.inode >= all * size {
            return Err(too_many());
        }
        let step = size / self.inode;
        let most = 65536 - step;
        let (groups, gdt, spare, ipg, table) = loop {
            let groups = (self.blocks - first).div_ceil(per);
            let gdt = (groups * desc).div_ceil(size);
            let spare = self.spare(per, desc, gdt)?;
            let mut copy = 1 + gdt + spare;
            if self.incompat & META_BG != 0 {
                copy = 2;
            } else if copy > per / 4 * 3 {
                // Descriptors that would fill the groups are spread over them.
                self.incompat |= META_BG;
                self.compat &= !RESIZE;
                continue;
            }
            // The inodes of a group fill the blocks of their table, or else the
            // bytes of their bitmap.
            let each = want.max(ORPHANS).div_ceil(groups).next_multiple_of(step);
            let mut ipg = each - each % 8;
            if ipg * groups < ORPHANS {
                ipg += 8;
            }
            if ipg > 8 * size {
                // More groups have room for more inodes.
                if per <= 256 * ratio {
                    return Err(no_inodes());
                }
                per -= 8 * ratio;
                self.blocks = all;
                continue;
            }
            ipg = ipg.min(most);
            if ipg * groups >= 1 << 32 {
                // Rounded up, there would be more than a number of 32 bits counts.
                ipg = (each - step) / 8 * 8;
            }
            let table = (ipg * self.inode).div_ceil(size);
            if 2 + table + copy + usize::from(groups > 1) > per {
                return Err(no_inodes());
            }
            let copies = if self.has_copy(groups - 1, groups) {
                copy
            } else {
                0
            };
            let needs = 2 + table + copies;
            let rest = (self.blocks - first) % per;
            if rest != 0 && rest < needs + 50 {
                if groups == 1 {
                    return Err(too_small());
                }
                // The last group would be all tables.
                reserved = keep * (self.blocks - rest) / self.blocks;
                self.blocks -= rest;
                continue;
            }
            break (groups, gdt, spare, ipg, table);
        };
        let mut plan = Plan {
            first,
            per,
            groups,
            ipg,
            table,
            desc,
            gdt,
            spare,
            reserved,
            space: Space::new(self.blocks, 1),
            tables: vec![Tables::default(); groups],
            inodes: Vec::new(),
            contents: Vec::new(),
            copied: files::Copied::default(),
            journal: Vec::new(),
            quotas: Default::default(),
            sign: 0,
            last_inode: 0,
            overhead: 0,
            written: 0,
            small: false,
            crowded: false,
            opt: self,
        };
        for &at in &plan.opt.damaged {
            plan.space.mark(at, 1);
        }
        plan.place_tables()?;
        plan.make_files()?;
        Ok(plan)
    }

    /// The first block of the first group. A block of 1 KB comes before it where there are
    /// no clusters.
    fn first(&self) -> usize {
        usize::from(self.size == 1024 && self.restrict & CLUSTERS == 0)
    }
    /// Bytes of a descriptor, and blocks of a group.
    fn shape(&self) -> (usize, usize) {
        let desc = if self.incompat & WIDE != 0 { 64 } else { 32 };
        let per = self.per.unwrap_or(8 * self.size).min(65528);
        (desc, per * self.cluster)
    }
    /// Blocks of the descriptors that a filesystem needs when it grows to a
    /// size, without those it has.
    fn room(&self, most: usize, per: usize, desc: usize, gdt: usize) -> usize {
        let groups = (most - self.first()).div_ceil(per);
        let blocks = (groups * desc).div_ceil(self.size);
        blocks.saturating_sub(gdt).min(self.size / 4)
    }
    /// Whether the size to grow to asks for blocks of their own.
    pub fn keeps_room(&self) -> bool {
        let (desc, per) = self.shape();
        let groups = self.blocks.saturating_sub(self.first()).div_ceil(per);
        let gdt = (groups * desc).div_ceil(self.size);
        self.growth
            .is_some_and(|most| self.room(most, per, desc, gdt) > 0)
    }
    /// Blocks after the descriptors that keep room for more of them.
    fn spare(&mut self, per: usize, desc: usize, gdt: usize) -> Result<usize> {
        if self.incompat & META_BG != 0 {
            return Ok(0);
        }
        // The usual room is for more than what needs no block of its own.
        let asked = self
            .growth
            .map_or(0, |most| self.room(most, per, desc, gdt));
        let most = self.blocks.saturating_mul(1024).min((1 << 32) - 1);
        let usual = self.room(most, per, desc, gdt);
        if asked > 0 {
            self.compat |= RESIZE;
        }
        if self.compat & RESIZE == 0 {
            return Ok(0);
        }
        if !self.sparse() {
            return Err(Error::other(
                "reserved online resize blocks not supported on non-sparse filesystem",
            ));
        }
        Ok(if asked > 0 { asked } else { usual })
    }
}

impl Plan<'_> {
    fn base(&self, g: usize) -> usize {
        self.first + g * self.per
    }
    /// The block after the superblock of a group, which is 1 KB into the disk in the first.
    fn behind(&self, g: usize) -> usize {
        let late = g == 0 && self.first == 0 && self.opt.size == 1024;
        self.base(g) + 1 + usize::from(late)
    }
    /// The blocks that so many of a file, and of its map, take from the others.
    fn held(&self, blocks: usize, index: usize) -> usize {
        let ratio = self.opt.cluster;
        blocks.next_multiple_of(ratio) + index * ratio
    }
    fn span(&self, g: usize) -> Range<usize> {
        self.base(g)..(self.base(g) + self.per).min(self.opt.blocks)
    }
    fn has_copy(&self, g: usize) -> bool {
        self.opt.has_copy(g, self.groups)
    }
    fn backups(&self) -> impl Iterator<Item = usize> + '_ {
        (1..self.groups).filter(|&g| self.has_copy(g))
    }
    pub fn is_packed(&self) -> bool {
        self.opt.packed && self.opt.incompat & FLEX != 0
    }
    fn flex(&self) -> usize {
        if self.is_packed() {
            self.groups.next_power_of_two()
        } else if self.opt.incompat & FLEX != 0 {
            self.opt.flex
        } else {
            1
        }
    }

    /// The blocks that have to be good: the first superblock, and what is behind it.
    pub fn needs(&self) -> RangeInclusive<usize> {
        self.first..=self.behind(0) + self.gdt
    }
    /// The damaged block for which this keeps a bitmap or a table of inodes elsewhere than another
    /// plan for the same volume, which knows less of them.
    pub fn moves(&self, other: &Self) -> Option<usize> {
        let places = |tables: &Tables| [tables.blocks, tables.inodes, tables.table];
        let pairs = other.tables.iter().zip(&self.tables);
        let mut pairs = pairs.map(|(old, new)| places(old).into_iter().zip(places(new)));
        let moved = pairs.find(|pair| pair.clone().any(|(old, new)| old != new))?;
        // Each one is in the first free place that is large enough, so the block follows the old
        // place closely.
        let damaged = &self.opt.damaged;
        let next = |from| {
            let later = &damaged[damaged.partition_point(|&at| at < from)..];
            let is_new = |at: &&usize| other.opt.damaged.binary_search(at).is_err();
            later.iter().find(is_new).map(|&at| (at - from, at))
        };
        let near = moved
            .filter(|(old, new)| old != new)
            .filter_map(|(old, _)| next(old))
            .min();
        near.map(|(_, at)| at).or(damaged.first().copied())
    }
    /// The copies of the superblock that have one of the damaged blocks.
    pub fn damaged_copies(&self) -> Vec<usize> {
        let bad = |at: &usize| self.opt.damaged.binary_search(at).is_ok();
        let starts = self.backups().map(|g| self.base(g));
        starts
            .filter(|&at| (at..=at + self.gdt).any(|at| bad(&at)))
            .collect()
    }
    pub fn stats(&self) -> Stats {
        let blocks = self.opt.blocks;
        let entries = (self.gdt + self.spare) * (self.opt.size / self.desc);
        Stats {
            blocks,
            inodes: self.ipg * self.groups,
            reserved: self.reserved,
            groups: self.groups,
            first: self.first,
            per: self.per,
            journal: self.journal.len(),
            small: self.small,
            crowded: self.crowded,
            backups: self.backups().map(|g| self.base(g)).collect(),
            most: (self.opt.compat & RESIZE != 0).then_some(entries * self.per),
        }
    }
    /// Where a group keeps descriptors, of which blocks of them, and how many
    /// blocks are left free for more.
    fn descriptors(&self, g: usize) -> Option<(usize, Range<usize>, usize)> {
        let at = if self.has_copy(g) {
            self.behind(g)
        } else {
            self.base(g)
        };
        if self.opt.incompat & META_BG == 0 {
            return self.has_copy(g).then_some((at, 0..self.gdt, self.spare));
        }
        // Those of the groups that one block describes are in the first, the
        // second, and the last of these.
        let each = self.opt.size / self.desc;
        let block = g / each;
        [0, 1, each - 1]
            .contains(&(g % each))
            .then_some((at, block..block + 1, 0))
    }

    /// Put the copies of the superblock, the bitmaps, and the inode tables.
    fn place_tables(&mut self) -> Result<()> {
        self.space.mark(0, self.behind(0) - 1);
        for g in 0..self.groups {
            if self.has_copy(g) {
                self.space.mark(self.behind(g) - 1, 1);
            }
            if let Some((at, blocks, spare)) = self.descriptors(g) {
                self.space.mark(at, blocks.len() + spare);
            }
        }
        let full = || no_room("the group tables");
        let flex = self.flex();
        let stride = self.opt.stride;
        if flex == 1 && stride > 0 {
            // The bitmaps are apart, not all on one disk of an array.
            for g in 0..self.groups {
                let span = self.span(g);
                let table = self.space.room(span.start, self.table).ok_or_else(full)?;
                let start = table + self.table;
                let goal = start + (stride * g) % span.end.saturating_sub(start).max(1);
                // One that would be in the last block goes to the start of the
                // group, before the table.
                let last = span.end - 1;
                let mut next = || {
                    let mut free = [goal, span.start]
                        .into_iter()
                        .filter_map(|at| self.space.free(at).map(|run| run.start));
                    let at = free.find(|&at| at < last)?;
                    self.space.mark(at, 1);
                    Some(at)
                };
                let (blocks, inodes) = next().zip(next()).ok_or_else(full)?;
                let table = self.space.room(span.start, self.table).ok_or_else(full)?;
                if table + self.table > span.end {
                    return Err(full());
                }
                self.space.mark(table, self.table);
                self.tables[g] = Tables {
                    blocks,
                    inodes,
                    table,
                };
            }
            return Ok(());
        }
        for leader in (0..self.groups).step_by(flex) {
            let count = flex.min(self.groups - leader);
            // A group that is alone among those kept together gets the room of all.
            let slots = if count == 1 { flex } else { count };
            let blocks = self.space.room(self.base(leader), slots).ok_or_else(full)?;
            let inodes = self.space.room(blocks + slots, slots).ok_or_else(full)?;
            let mut at = inodes + slots;
            for i in 0..count {
                let table = self.space.room(at, self.table).ok_or_else(full)?;
                // Groups that are on their own keep their tables to themselves.
                if flex == 1 && table + self.table > self.span(leader).end {
                    return Err(full());
                }
                at = table + self.table;
                self.tables[leader + i] = Tables {
                    blocks: blocks + i,
                    inodes: inodes + i,
                    table,
                };
            }
            for tables in &self.tables[leader..leader + count] {
                self.space.mark(tables.blocks, 1);
                self.space.mark(tables.inodes, 1);
                self.space.mark(tables.table, self.table);
            }
        }
        Ok(())
    }

    /// Lay out the files that every filesystem starts with.
    fn make_files(&mut self) -> Result<()> {
        let size = self.opt.size;
        let mode = 0o40000 | self.opt.permissions;
        let owner = self.opt.owner;
        self.space.join(self.opt.cluster);
        let room = self.room_at_first();
        self.make_directory(ROOT, 1, mode, owner)?;
        // The original keeps this one in its inode at first, and counts that as a block.
        let blocks = directory_blocks(size) - usize::from(self.has_inline());
        self.make_directory(LOST_FOUND, blocks, 0o40700, (0, 0))?;
        let damaged = self.list_damaged()?;
        // The original leaves out the block of the resize inode, and damaged blocks.
        let files = self.space.used(0..self.opt.blocks) - damaged;
        if self.opt.compat & RESIZE != 0 {
            self.make_resize_inode()?;
        }
        let mut data = 0;
        if self.opt.compat & JOURNAL != 0 && self.opt.apart.is_none() {
            data += self.make_journal(room)?;
        }
        if self.opt.incompat & MMP != 0 {
            self.make_sign()?;
        }
        self.make_quotas()?;
        if self.opt.compat & ORPHAN_FILE != 0 {
            self.make_orphan_file()?;
        }
        self.overhead = (files - self.held(1, 0) - self.held(blocks, 0) + data) / self.opt.cluster;
        self.last_inode = self.first_inodes();
        if self.opt.sums() {
            for n in [3, 4, 5, 6, 7, 8, 9, 10] {
                if self.inodes.iter().all(|inode| inode.number != n) {
                    self.keep_inode(n, vec![0; self.opt.inode]);
                }
            }
        }
        self.written = lifetime::kilobytes(self);
        Ok(())
    }

    /// Give the first inode the damaged blocks. It always has a map of pointers.
    /// Tell how many blocks they take from the others.
    fn list_damaged(&mut self) -> Result<usize> {
        let damaged = std::mem::take(&mut self.opt.damaged);
        let taken = self.space.take(0, self.pointers(damaged.len()));
        let mut index = taken
            .ok_or_else(|| no_room("the list of damaged blocks"))?
            .into_iter();
        let mut blocks = damaged.iter().copied();
        let map = self.chain(damaged.len(), &mut |is_index| {
            if is_index {
                index.next()
            } else {
                blocks.next()
            }
        });
        let map = map.ok_or_else(|| no_room("the list of damaged blocks"))?;
        let mut inode = vec![0; self.opt.inode];
        put32(&mut inode, 4, damaged.len() * self.opt.size);
        for at in [8, 12, 16] {
            put32(&mut inode, at, self.opt.time);
        }
        let ratio = self.opt.cluster;
        let clusters = damaged.chunk_by(|a, b| a / ratio == b / ratio).count();
        let taken = (clusters + map.index.len()) * ratio;
        put_sectors(&mut inode, taken * (self.opt.size / 512));
        inode[40..100].copy_from_slice(&map.body);
        self.contents.extend(map.index);
        self.keep_inode(1, inode);
        self.opt.damaged = damaged;
        Ok(taken)
    }

    fn keep_inode(&mut self, number: usize, mut bytes: Vec<u8>) {
        if self.opt.sums() {
            let sum = inode_sum(self.opt.state(), number, &bytes);
            put(&mut bytes, 0x7c, sum);
            if bytes.len() > 128 && word(&bytes, 128) >= 4 {
                put(&mut bytes, 0x82, sum >> 16);
            }
        }
        self.inodes.push(Inode { number, bytes });
    }
    fn make_inode(&self, mode: usize, links: usize, bytes: usize, map: &Map) -> Vec<u8> {
        let mut inode = vec![0; self.opt.inode];
        put(&mut inode, 0, mode);
        put32(&mut inode, 4, bytes);
        for at in [8, 12, 16] {
            put32(&mut inode, at, self.opt.time);
        }
        put(&mut inode, 26, links);
        let blocks = self.held(map.blocks.len(), map.index.len());
        put_sectors(&mut inode, blocks * (self.opt.size / 512));
        inode[40..100].copy_from_slice(&map.body);
        put32(&mut inode, 108, bytes >> 32);
        if inode.len() > 128 {
            put(&mut inode, 128, 32);
            put32(&mut inode, 144, self.opt.time);
        }
        if self.has_extents() {
            put32(&mut inode, 32, EXTENTS_FLAG);
        }
        inode
    }
    fn has_inline(&self) -> bool {
        self.opt.incompat & INLINE != 0
    }
    fn has_extents(&self) -> bool {
        self.opt.incompat & EXTENTS != 0
    }
    /// The state that checksums of the blocks of an inode start from.
    fn seed(&self, number: usize) -> u32 {
        let state = crc32c(self.opt.state(), &(number as u32).to_le_bytes());
        crc32c(state, &[0; 4])
    }

    fn make_directory(
        &mut self,
        number: usize,
        count: usize,
        mode: usize,
        owner: (u32, u32),
    ) -> Result<()> {
        let size = self.opt.size;
        let mut group = (number - 1) / self.ipg;
        group -= group % self.flex();
        let goal = if group == 0 { 0 } else { self.base(group) };
        let map = self
            .map(number, goal, count)
            .ok_or_else(|| no_room("directories"))?;
        let room = if self.opt.sums() { size - 12 } else { size };
        for (i, &at) in map.blocks.iter().enumerate() {
            let mut block = vec![0; size];
            let typed = usize::from(self.opt.incompat & FILETYPE != 0) * 2;
            let mut entry = |at: usize, end: usize, inode: usize, name: &[u8]| {
                put32(&mut block, at, inode);
                // 65536 does not fit, and is written as 65535.
                put(&mut block, at + 4, (end - at).min(65535));
                block[at + 6] = name.len() as u8;
                block[at + 7] = if inode == 0 { 0 } else { typed as u8 };
                block[at + 8..at + 8 + name.len()].copy_from_slice(name);
            };
            match (i, number) {
                (0, ROOT) => {
                    entry(0, 12, ROOT, b".");
                    entry(12, 24, ROOT, b"..");
                    entry(24, room, LOST_FOUND, b"lost+found");
                }
                (0, _) => {
                    entry(0, 12, number, b".");
                    if self.has_inline() {
                        entry(12, 24, ROOT, b"..");
                        entry(24, room, 0, b"");
                    } else {
                        entry(12, room, ROOT, b"..");
                    }
                }
                _ => entry(0, room, 0, b""),
            }
            if self.opt.sums() {
                put(&mut block, room + 4, 12);
                block[room + 7] = 0xde;
                let sum = crc32c(self.seed(number), &block[..room]);
                put32(&mut block, room + 8, sum as usize);
            }
            self.contents.push((at, block));
        }
        let links = if number == ROOT { 3 } else { 2 };
        let mut inode = self.make_inode(mode, links, count * size, &map);
        for (value, low, high) in [(owner.0, 2, 120), (owner.1, 24, 122)] {
            put(&mut inode, low, value as usize & 0xffff);
            put(&mut inode, high, value as usize >> 16);
        }
        if number != ROOT && self.has_inline() {
            put32(&mut inode, 160, files::ATTRIBUTES);
        }
        self.contents.extend(map.index);
        self.keep_inode(number, inode);
        Ok(())
    }

    /// The inode that holds the blocks kept for descriptors. Each of these
    /// lists its copies in the other groups.
    fn make_resize_inode(&mut self) -> Result<()> {
        let size = self.opt.size;
        let each = size / 4;
        let first = &self.tables[0];
        let goal = first.blocks.min(first.table) + 1 + self.table;
        let double = self
            .space
            .take(goal, 1)
            .ok_or_else(|| no_room("the resize inode"))?[0];
        // Those of the others are as far into their groups, by the original's count.
        let first = self.behind(0);
        let copies: Vec<_> = self.backups().map(|g| first + g * self.per).collect();
        let mut top = vec![0; size];
        for i in self.gdt..self.gdt + self.spare {
            let at = first + i;
            put32(&mut top, i % each * 4, at);
            let mut block = vec![0; size];
            for (k, copy) in copies.iter().enumerate() {
                put32(&mut block, k * 4, copy + i);
            }
            self.contents.push((at, block));
        }
        self.contents.push((double, top));
        let mut body = [0; 60];
        put32(&mut body, 13 * 4, double);
        let map = Map {
            blocks: Vec::new(),
            index: Vec::new(),
            body,
        };
        let bytes = (12 + each + each * each) * size;
        let mut inode = self.make_inode(0o100600, 1, bytes, &map);
        // Each counts with a cluster, though most of these have none for themselves.
        let blocks = self.held(0, 1 + self.spare * (1 + copies.len()));
        put_sectors(&mut inode, blocks * (size / 512));
        put32(&mut inode, 32, 0);
        self.keep_inode(RESIZE_INODE, inode);
        Ok(())
    }

    /// The first block to try for a journal with extents: in the middle, in the
    /// group with the most room.
    fn journal_goal(&self) -> usize {
        if self.opt.packed {
            return 0;
        }
        let flex = self.flex();
        let middle = (self.opt.blocks / 2 - self.first) / self.per;
        let (from, to) = if flex > 1 && middle > flex {
            // The tables of the groups after the leader may fill some of these.
            let full = |g: &usize| {
                self.space
                    .free(self.base(*g))
                    .is_none_or(|run| run.start >= self.span(*g).end)
            };
            let mut start = middle - middle % flex;
            while start + 1 < self.groups && full(&start) {
                start += 1;
            }
            (start, start + 1)
        } else {
            (middle.saturating_sub(1), middle + 1)
        };
        let mut best = (0, 0);
        for g in from..=to.min(self.groups - 1) {
            let span = self.span(g);
            let free = span.len() - self.space.used(span.clone());
            if free > best.0 {
                best = (free, span.start);
            }
        }
        best.1
    }
    /// The free blocks when no file is there yet, with the damaged ones. With flex_bg the
    /// original counts the bitmaps and the tables of inodes only later.
    fn room_at_first(&self) -> usize {
        let mut used = self.space.used(0..self.opt.blocks) - self.opt.damaged.len();
        if self.opt.incompat & FLEX != 0 {
            used -= self.groups * (2 + self.table);
        }
        (self.opt.blocks - used) / self.opt.cluster * self.opt.cluster
    }

    /// Lay out the journal, and return the blocks that it adds to the overhead.
    fn make_journal(&mut self, room: usize) -> Result<usize> {
        let size = self.opt.size;
        let mut fast = 0;
        let count = match self.opt.journal.or(journal_blocks(self.opt.blocks)) {
            Some(count) => {
                if self.opt.compat & FAST_COMMIT != 0 {
                    fast = self.opt.fast.unwrap_or(count / 64);
                }
                let asked = self.opt.journal.is_some() || fast > 0 && self.opt.fast.is_some();
                self.crowded = asked && count + fast > room / 2;
                count + fast
            }
            None => {
                self.small = true;
                self.opt.compat &= !(JOURNAL | ORPHAN_FILE);
                return Ok(0);
            }
        };
        let goal = match self.opt.from {
            Some(at) => at,
            None if self.has_extents() => self.journal_goal(),
            None => 0,
        };
        let map = self
            .map(JOURNAL_INODE, goal, count)
            .ok_or_else(|| no_room("the journal, or it would be in too many pieces"))?;
        let mut block = vec![0; size];
        let numbers = [0xc03b_3998, 4, 0, size, count, 1, 1, 0];
        for (i, number) in numbers.into_iter().enumerate() {
            block[i * 4..i * 4 + 4].copy_from_slice(&(number as u32).to_be_bytes());
        }
        block[0x30..0x40].copy_from_slice(&self.opt.uuid.0);
        block[0x43] = 1;
        block[0x54..0x58].copy_from_slice(&(fast as u32).to_be_bytes());
        let inode = self.make_inode(0o100600, 1, count * size, &map);
        self.contents.push((map.blocks[0], block));
        self.contents.extend(map.index);
        self.journal = map.blocks;
        self.keep_inode(JOURNAL_INODE, inode);
        Ok(self.held(count, 0))
    }

    /// The block that a host signs, over and over, while it has this mounted.
    fn make_sign(&mut self) -> Result<()> {
        let at = self.space.take_run(0, 1);
        self.sign = at.ok_or_else(|| no_room("the block of mmp"))?.start;
        let mut block = vec![0; self.opt.size];
        put32(&mut block, 0, 0x4d_4d50);
        // Nobody uses it.
        put32(&mut block, 4, 0xff4d_4d50);
        put32(&mut block, 8, self.opt.time);
        put32(&mut block, 12, self.opt.time >> 32);
        for (name, place) in [(&self.opt.host, 16..80), (&self.opt.disk, 80..112)] {
            let len = name.len().min(place.len());
            block[place.start..place.start + len].copy_from_slice(&name[..len]);
        }
        put(&mut block, 112, self.opt.seconds());
        if self.opt.sums() {
            let sum = crc32c(self.opt.state(), &block[..1020]);
            put32(&mut block, 1020, sum as usize);
        }
        self.contents.push((self.sign, block));
        Ok(())
    }

    fn make_orphan_file(&mut self) -> Result<()> {
        let size = self.opt.size;
        let usual = orphan_blocks(self.opt.blocks);
        let count = self.opt.orphans.unwrap_or(usual);
        let count = count.next_multiple_of(self.opt.cluster);
        let number = self.orphans();
        let map = self
            .map(number, 0, count)
            .ok_or_else(|| no_room("the orphan file"))?;
        for &at in &map.blocks {
            let mut block = vec![0; size];
            put32(&mut block, size - 8, 0x0b10_ca04);
            if self.opt.sums() {
                let state = crc32c(self.seed(number), &(at as u64).to_le_bytes());
                let sum = crc32c(state, &block[..size - 8]);
                put32(&mut block, size - 4, sum as usize);
            }
            self.contents.push((at, block));
        }
        let inode = self.make_inode(0o100600, 1, count * size, &map);
        self.contents.extend(map.index);
        self.keep_inode(number, inode);
        Ok(())
    }

    /// Give a file its blocks, from a goal on, and map them.
    fn map(&mut self, number: usize, goal: usize, count: usize) -> Option<Map> {
        if self.has_extents() {
            self.map_extents(number, goal, count)
        } else {
            self.map_blocks(goal, count)
        }
    }
    /// By number: twelve in the inode, and the others in blocks of numbers, one,
    /// two, and three deep. Each of those comes before what it lists.
    fn map_blocks(&mut self, goal: usize, count: usize) -> Option<Map> {
        let all = count + self.pointers(count);
        let mut taken = self.space.take(goal, all)?.into_iter();
        self.chain(count, &mut |_| taken.next())
    }
    /// How many blocks of numbers a file of so many needs.
    fn pointers(&self, count: usize) -> usize {
        let each = self.opt.size / 4;
        let mut index = 0;
        let mut rest = count.saturating_sub(12);
        for depth in 1..4 {
            let part = rest.min(each.pow(depth));
            for level in 1..=depth {
                index += part.div_ceil(each.pow(level));
            }
            rest -= part;
        }
        index
    }
    /// The map of a file with so many blocks. Each comes from a function that is told
    /// whether it is one of numbers.
    fn chain(&self, count: usize, next: &mut dyn FnMut(bool) -> Option<usize>) -> Option<Map> {
        fn fill(
            next: &mut dyn FnMut(bool) -> Option<usize>,
            map: &mut Map,
            (size, count): (usize, usize),
            depth: usize,
        ) -> Option<usize> {
            let at = next(depth > 0)?;
            if depth == 0 {
                map.blocks.push(at);
                return Some(at);
            }
            let place = map.index.len();
            map.index.push((at, vec![0; size]));
            for i in 0..size / 4 {
                if map.blocks.len() == count {
                    break;
                }
                let below = fill(next, map, (size, count), depth - 1)?;
                put32(&mut map.index[place].1, i * 4, below);
            }
            Some(at)
        }
        let mut map = Map {
            blocks: Vec::with_capacity(count),
            index: Vec::new(),
            body: [0; 60],
        };
        for i in 0..15 {
            if map.blocks.len() == count {
                break;
            }
            let depth = (i + 1usize).saturating_sub(12);
            let at = fill(next, &mut map, (self.opt.size, count), depth)?;
            put32(&mut map.body, i * 4, at);
        }
        Some(map)
    }
    /// By extents, of which the inode holds four. When there is a fifth, all go
    /// to a block of their own, from just before the file on.
    fn map_extents(&mut self, number: usize, goal: usize, count: usize) -> Option<Map> {
        let size = self.opt.size;
        let most = (size - 12) / 12;
        let mut blocks: Vec<usize> = Vec::with_capacity(count);
        let mut runs = Vec::new();
        let mut leaves = Vec::new();
        let mut at = goal;
        while blocks.len() < count {
            let run = self.space.take_run(at, EXTENT.min(count - blocks.len()))?;
            runs.push((blocks.len(), run.start, run.len()));
            blocks.extend(run.clone());
            at = run.end;
            if runs.len() == 5 {
                leaves.extend(self.space.take(blocks[0] - 1, 1)?);
            }
        }
        // More of these blocks go after the file.
        if runs.len() > 4 {
            leaves.extend(self.space.take(at, runs.len().div_ceil(most) - 1)?);
        }
        if leaves.len() > 4 {
            return None;
        }
        let header = |node: &mut [u8], count, most, depth| {
            for (i, value) in [0xf30a, count, most, depth].into_iter().enumerate() {
                put(node, i * 2, value);
            }
        };
        let list = |node: &mut [u8], runs: &[(usize, usize, usize)]| {
            for (i, &(logical, at, count)) in runs.iter().enumerate() {
                let entry = &mut node[12 + i * 12..24 + i * 12];
                put32(entry, 0, logical);
                put(entry, 4, count);
                put(entry, 6, at >> 32);
                put32(entry, 8, at);
            }
        };
        let mut body = [0; 60];
        let mut index = Vec::new();
        // The original leaves the first four in the inode when it moves them.
        list(&mut body, &runs[..runs.len().min(4)]);
        if leaves.is_empty() {
            header(&mut body, runs.len(), 4, 0);
        } else {
            header(&mut body, leaves.len(), 4, 1);
        }
        for (i, (&leaf, runs)) in leaves.iter().zip(runs.chunks(most)).enumerate() {
            let entry = &mut body[12 + i * 12..24 + i * 12];
            entry.fill(0);
            put32(entry, 0, runs[0].0);
            put32(entry, 4, leaf);
            put(entry, 8, leaf >> 32);
            let mut block = vec![0; size];
            header(&mut block, runs.len(), most, 0);
            list(&mut block, runs);
            if self.opt.sums() {
                let end = 12 + most * 12;
                let sum = crc32c(self.seed(number), &block[..end]);
                put32(&mut block, end, sum as usize);
            }
            index.push((leaf, block));
        }
        Some(Map {
            blocks,
            index,
            body,
        })
    }
}

/// What the disk holds before the filesystem is written.
#[derive(Clone, Copy, PartialEq)]
pub enum Medium {
    /// Whatever was there.
    Used,
    /// Nothing but zeros, because the file is new.
    Fresh,
    /// Nothing but zeros, because they were just erased.
    Erased,
}

/// Where a filesystem goes: into a file or a device, from a byte on.
pub struct Ground<'a> {
    pub file: &'a mut File,
    pub start: usize,
    pub medium: Medium,
    /// What keeps the old contents of the blocks that are written.
    pub log: Option<&'a mut Undo>,
}
impl<'a> Ground<'a> {
    /// A file that is new, with nothing before the filesystem.
    pub fn fresh(file: &'a mut File) -> Self {
        Self {
            file,
            start: 0,
            medium: Medium::Fresh,
            log: None,
        }
    }
}
/// One of the things that make a filesystem of a disk, at a byte of it.
enum Step<'a> {
    Zero(usize, usize),
    Write(usize, &'a [u8]),
    /// A part of a file.
    Copy(&'a files::Part, &'a source::Original),
    /// All that came before has to be on the disk.
    Settle,
}
type Take<'a> = dyn FnMut(Step<'_>) -> Result<()> + 'a;

impl Plan<'_> {
    /// Write everything, the superblock in use last. The names of files that got shorter
    /// since their places were laid out come back, with zeros where they ended.
    pub fn write(&self, ground: Ground<'_>) -> Result<Vec<PathBuf>> {
        let Ground {
            file,
            start,
            medium,
            log,
        } = ground;
        if let Some(log) = log {
            let size = self.opt.size;
            let mut blocks = Vec::new();
            self.steps(medium, &mut |step| {
                let (at, len) = match step {
                    Step::Zero(at, len) => (at, len),
                    Step::Write(at, data) => (at, data.len()),
                    Step::Copy(part, _) => (part.at, part.len),
                    Step::Settle => return Ok(()),
                };
                blocks.push(at / size..(at + len).div_ceil(size));
                Ok(())
            })?;
            blocks.sort_unstable_by_key(|run| run.start);
            log.keep(file, size, blocks)?;
        }
        let mut open: Option<(usize, File)> = None;
        let mut shorter = Vec::new();
        let mut buffer = Vec::new();
        self.steps(medium, &mut |step| match step {
            Step::Zero(at, len) => erase::zero(file, start + at, len),
            Step::Write(at, data) => write(file, start + at, data),
            Step::Copy(part, original) => {
                let from = match &open {
                    Some((number, from)) if *number == part.file => from,
                    _ => &open.insert((part.file, original.open()?)).1,
                };
                buffer.resize(1 << 20, 0);
                for done in (0..part.len).step_by(buffer.len()) {
                    let len = buffer.len().min(part.len - done);
                    let there = source::fill(from, &mut buffer[..len], part.from + done)?;
                    buffer[there..len].fill(0);
                    let due = original.len.saturating_sub(part.from + done).min(len);
                    if there < due && shorter.last() != Some(&original.path) {
                        shorter.push(original.path.clone());
                    }
                    write(file, start + part.at + done, &buffer[..len])?;
                }
                Ok(())
            }
            Step::Settle => file.sync_all(),
        })?;
        Ok(shorter)
    }
    fn steps(&self, medium: Medium, take: &mut Take<'_>) -> Result<()> {
        let size = self.opt.size;
        let bytes = self.opt.blocks * size;
        if self.is_journal() {
            return self.device_steps(medium, take);
        }
        let zero = |take: &mut Take<'_>, start: usize, len: usize| {
            if medium == Medium::Used {
                take(Step::Zero(start, len))?;
            }
            Ok::<_, Error>(())
        };
        if self.opt.only {
            return self.write_superblocks(take, false);
        }
        // No older signature may be left, at the start or at the end.
        zero(take, 0, bytes.min(1 << 16))?;
        zero(take, bytes.saturating_sub(1 << 16), bytes.min(1 << 16))?;
        if !self.opt.lazy_tables || !self.opt.flags() {
            for tables in &self.tables {
                zero(take, tables.table * size, self.table * size)?;
            }
        }
        if !self.opt.lazy_journal || !self.has_extents() {
            for run in self.journal.chunk_by(|a, b| a + 1 == *b) {
                zero(take, run[0] * size, run.len() * size)?;
            }
        }
        for (at, block) in &self.contents {
            take(Step::Write(at * size, block))?;
        }
        for part in &self.copied.parts {
            take(Step::Copy(part, &self.copied.from[part.file]))?;
        }
        let mut inodes: Vec<_> = self.inodes.iter().collect();
        inodes.sort_unstable_by_key(|inode| inode.number);
        let mut inodes = inodes.into_iter().peekable();
        // The first inodes, with the rest of the blocks they are in.
        for (g, tables) in self.tables.iter().enumerate() {
            let used = self.used_inodes(g);
            if used == 0 {
                break;
            }
            let mut start = vec![0; (used * self.opt.inode).next_multiple_of(size)];
            while let Some(inode) = inodes.next_if(|inode| (inode.number - 1) / self.ipg == g) {
                let at = (inode.number - 1) % self.ipg * self.opt.inode;
                start[at..at + self.opt.inode].copy_from_slice(&inode.bytes);
            }
            take(Step::Write(tables.table * size, &start))?;
        }
        self.write_superblocks(take, medium == Medium::Erased || !self.opt.lazy_tables)
    }
    /// Write the bitmaps, the descriptors, and the superblocks.
    fn write_superblocks(&self, take: &mut Take<'_>, zeroed: bool) -> Result<()> {
        let size = self.opt.size;
        let only = self.opt.only;
        let descriptors = if only {
            self.write_groups(&mut |_| Ok(()), zeroed)?
        } else {
            self.write_groups(take, zeroed)?
        };
        let superblock = self.superblock();
        for g in (0..self.groups).rev() {
            if let Some((at, blocks, _)) = self.descriptors(g) {
                let bytes = blocks.start * size..blocks.end * size;
                take(Step::Write(at * size, &descriptors[bytes]))?;
            }
            if !self.has_copy(g) {
                continue;
            }
            let mut copy = superblock.clone();
            put(&mut copy, 90, g.min(65535));
            // Only the superblock in use says that the filesystem is clean.
            // One that was written alone has errors as well, so that a check comes first.
            put(&mut copy, 58, usize::from(g == 0) | usize::from(only) << 1);
            if self.opt.sums() {
                let sum = crc32c(u32::MAX, &copy[..1020]);
                put32(&mut copy, 1020, sum as usize);
            }
            if g == 0 {
                take(Step::Settle)?;
                take(Step::Write(1024, &copy))?;
            } else {
                copy.resize(size, 0);
                take(Step::Write(self.base(g) * size, &copy))?;
            }
        }
        take(Step::Settle)
    }
    /// The inode of the file of orphans, after that of the projects if there is one.
    fn orphans(&self) -> usize {
        ORPHANS + usize::from(self.counts(2))
    }
    fn first_inodes(&self) -> usize {
        self.orphans() - usize::from(self.opt.compat & ORPHAN_FILE == 0)
    }
    /// How many of the inodes in use are in a group.
    fn used_inodes(&self, g: usize) -> usize {
        self.last_inode.saturating_sub(g * self.ipg).min(self.ipg)
    }

    /// Whether nothing is in a group but its own tables, so that its bitmap can
    /// be told from the descriptor. The last group always has one.
    fn is_unused(&self, g: usize) -> bool {
        let (span, tables) = (self.span(g), &self.tables[g]);
        let own = [
            (tables.blocks, 1),
            (tables.inodes, 1),
            (tables.table, self.table),
        ];
        let own = own.iter().filter(|(at, _)| span.contains(at));
        let own: usize = if self.opt.cluster == 1 {
            own.map(|(_, count)| count).sum()
        } else {
            let mut space = Space::new(self.opt.blocks, self.opt.cluster);
            own.for_each(|&(at, count)| space.mark(at, count));
            space.used(span.clone())
        };
        self.opt.flags() && g + 1 < self.groups && !self.has_copy(g) && self.space.used(span) == own
    }

    /// Write the bitmaps, and return the descriptors.
    fn write_groups(&self, take: &mut Take<'_>, zeroed: bool) -> Result<Vec<u8>> {
        let size = self.opt.size;
        let state = self.opt.state();
        let ratio = self.opt.cluster;
        let mut descriptors = vec![0; self.gdt * size];
        let mut folders = vec![0; self.groups];
        for inode in &self.inodes {
            if word(&inode.bytes, 0) >> 12 == 4 {
                folders[(inode.number - 1) / self.ipg] += 1;
            }
        }
        for (g, tables) in self.tables.iter().enumerate() {
            let d = &mut descriptors[g * self.desc..(g + 1) * self.desc];
            let span = self.span(g);
            let taken = self.space.used(span.clone());
            let used = self.used_inodes(g);
            for (value, low) in [(tables.blocks, 0), (tables.inodes, 4), (tables.table, 8)] {
                put32(d, low, value);
            }
            put(d, 12, (span.len() - taken) / ratio);
            put(d, 14, self.ipg - used);
            put(d, 16, folders[g]);
            let mut flags = if zeroed { TABLE_ZEROED } else { 0 };
            // What is there when this is written alone is not known.
            if self.opt.flags() && !self.opt.only {
                if used == 0 {
                    flags |= INODES_UNUSED;
                }
                if self.is_unused(g) {
                    flags |= BLOCKS_UNUSED;
                }
                put(d, 28, self.ipg - used);
            }
            put(d, 18, flags);
            if flags & BLOCKS_UNUSED == 0 {
                let mut map = vec![0; size];
                for run in self.space.within(span.clone()) {
                    let run = run.start - span.start..run.end - span.start;
                    set(&mut map, run.start / ratio..run.end / ratio);
                }
                set(&mut map, span.len() / ratio..size * 8);
                take(Step::Write(tables.blocks * size, &map))?;
                if self.opt.sums() {
                    let sum = crc32c(state, &map[..self.per / ratio / 8]) as usize;
                    put(d, 24, sum);
                    if self.desc > 32 {
                        put(d, 56, sum >> 16);
                    }
                }
            }
            if flags & INODES_UNUSED == 0 {
                let mut map = vec![0; size];
                set(&mut map, 0..used);
                set(&mut map, self.ipg..size * 8);
                take(Step::Write(tables.inodes * size, &map))?;
                if self.opt.sums() {
                    let sum = crc32c(state, &map[..self.ipg / 8]) as usize;
                    put(d, 26, sum);
                    if self.desc > 32 {
                        put(d, 58, sum >> 16);
                    }
                }
            }
            let sum = if self.opt.sums() {
                group_sum(state, g, d)
            } else if self.opt.flags() {
                group_sum_16(&self.opt.uuid.0, g, d)
            } else {
                0
            };
            put(d, 30, sum);
        }
        Ok(descriptors)
    }

    fn superblock(&self) -> Vec<u8> {
        let opt = &self.opt;
        let mut sb = vec![0; 1024];
        let log = opt.size.trailing_zeros() as usize - 10;
        let free = opt.blocks - self.space.used(0..opt.blocks);
        let inodes = self.ipg * self.groups;
        let extra = opt.inode > 128;
        for (at, value) in [
            (0, inodes),
            (4, opt.blocks),
            (8, self.reserved),
            (12, free),
            (16, inodes - self.last_inode),
            (20, self.first),
            (24, log),
            (28, log + opt.cluster.trailing_zeros() as usize),
            (32, self.per),
            (36, self.per / opt.cluster),
            (40, self.ipg),
            (48, opt.time),
            (64, opt.time),
            (72, opt.creator),
            (76, 1),
            (84, LOST_FOUND),
            (92, opt.compat),
            (96, opt.incompat),
            (100, opt.restrict),
            (0x100, opt.options),
            (0x108, opt.time),
            // Whether char has a sign, which directory hashes depend on.
            (
                0x160,
                if cfg!(any(target_arch = "x86_64", target_arch = "x86")) {
                    1
                } else {
                    2
                } | usize::from(opt.test) << 2,
            ),
            (0x170, opt.stripe),
            (0x178, self.written),
            (0x168, self.sign),
            (0x16c, self.sign >> 32),
            (0x248, self.overhead),
        ] {
            put32(&mut sb, at, value);
        }
        if opt.checks {
            put32(&mut sb, 68, 180 * 86400);
        }
        for (at, value) in [
            (54, if opt.checks { opt.mounts() } else { 65535 }),
            (56, 0xef53),
            (58, 1),
            (60, opt.errors),
            (88, opt.inode),
            (0xce, self.spare),
            (0xfe, if self.desc > 32 { self.desc } else { 0 }),
            (0x15c, if extra { 32 } else { 0 }),
            (0x15e, if extra { 32 } else { 0 }),
            (0x164, opt.stride),
            (
                0x166,
                if opt.incompat & MMP != 0 {
                    opt.seconds()
                } else {
                    opt.interval.unwrap_or(0)
                },
            ),
            (0x27c, opt.encoding.0),
            (0x27e, opt.encoding.1),
        ] {
            put(&mut sb, at, value);
        }
        sb[104..120].copy_from_slice(&opt.uuid.0);
        let len = opt.label.len().min(16);
        sb[120..120 + len].copy_from_slice(&opt.label[..len]);
        let len = opt.mounted.len().min(64);
        sb[136..136 + len].copy_from_slice(&opt.mounted[..len]);
        sb[0xec..0xfc].copy_from_slice(&opt.seed.0);
        sb[0xfc] = opt.hash as u8;
        if opt.incompat & FLEX != 0 {
            sb[0x174] = opt.flex.trailing_zeros() as u8;
        }
        if opt.sums() {
            sb[0x175] = 1;
        }
        if opt.incompat & ENCRYPT != 0 {
            // AES-256 in XTS mode for contents, and in CTS mode for names.
            sb[0x254..0x256].copy_from_slice(&[1, 4]);
        }
        if opt.compat & SPARSE_2 != 0 {
            let [first, last] = opt.chosen(self.groups);
            put32(&mut sb, 0x24c, first);
            put32(&mut sb, 0x250, last);
        }
        if opt.incompat & SEED != 0 {
            put32(&mut sb, 0x270, opt.state() as usize);
        }
        let find = |n| self.inodes.iter().find(|inode| inode.number == n);
        if let Some((uuid, number)) = opt.apart {
            sb[0xd0..0xe0].copy_from_slice(&uuid);
            put32(&mut sb, 0xe4, number);
        } else if opt.compat & JOURNAL != 0 {
            put32(&mut sb, 0xe0, JOURNAL_INODE);
            // Where an older journal is that this leaves as it is, its inode says.
            if let Some(inode) = find(JOURNAL_INODE).filter(|_| !opt.only) {
                sb[0xfd] = 1;
                sb[0x10c..0x148].copy_from_slice(&inode.bytes[40..100]);
                sb[0x148..0x14c].copy_from_slice(&inode.bytes[108..112]);
                sb[0x14c..0x150].copy_from_slice(&inode.bytes[4..8]);
            }
        }
        if opt.compat & ORPHAN_FILE != 0 {
            put32(&mut sb, 0x280, self.orphans());
        }
        for (at, number) in self.quota_files() {
            put32(&mut sb, at, number);
        }
        sb
    }
}

/// Set a range of bits.
fn set(map: &mut [u8], bits: Range<usize>) {
    let mut at = bits.start;
    while at < bits.end {
        if at.is_multiple_of(8) && at + 8 <= bits.end {
            map[at / 8] = 255;
            at += 8;
        } else {
            mark(map, at);
            at += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stride_keeps_the_tables_in_their_groups() {
        // The places that Debian 13's mke2fs gives the last of three groups.
        for (stride, want) in [
            (7678, (24573, 24574, 16385)),
            (7679, (24575, 16385, 16386)),
            (7680, (16897, 16898, 16385)),
        ] {
            let plan = Format {
                blocks: 24577,
                inode: 256,
                ratio: 4096,
                stride,
                compat: RESIZE,
                restrict: SPARSE,
                ..Format::default()
            };
            let plan = plan.plan().unwrap();
            let last = plan.tables[2];
            assert_eq!((last.blocks, last.inodes, last.table), want);
        }
        let plan = Format {
            blocks: 220_160,
            inode: 256,
            ratio: 4096,
            stride: 256,
            compat: RESIZE,
            restrict: SPARSE,
            ..Format::default()
        };
        let plan = plan.plan().unwrap();
        for (g, tables) in plan.tables.iter().enumerate() {
            for at in [tables.blocks, tables.inodes, tables.table + plan.table - 1] {
                assert!(plan.span(g).contains(&at), "group {g}: {at}");
            }
        }
    }
}
