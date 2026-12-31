//! Where ext2, ext3, and ext4 keep things, from the kernel.org ext4
//! documentation: the superblock, the group descriptors, the bitmaps, and
//! the checksums over them.
use super::*;
use crate::crc::{crc32c, group_sum, group_sum_16, inode_sum};
use std::cell::RefCell;

/// What stops the reading of an image, in the words of the original, with the
/// status that dumpe2fs leaves with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fault(pub &'static str, pub u8);
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Fault {}
impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        Error::other(fault)
    }
}
impl Fault {
    /// The fault that an error carries, if it is one.
    pub(super) fn of(e: &Error) -> Option<Fault> {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            return Some(SHORT);
        }
        e.get_ref()?.downcast_ref().copied()
    }
    /// Whether reading on without checksums can get past this.
    pub(super) fn is_checksum(self) -> bool {
        self == SUM || self == SUM_TYPE
    }
    /// Whether the superblock is damaged, and not one of a kind that is not known.
    pub(super) fn is_damage(self) -> bool {
        [MAGIC, SUM, SUM_TYPE, CORRUPT, DESCRIPTOR].contains(&self)
    }
}
const MAGIC: Fault = Fault("Bad magic number in super-block", 19);
const REVISION: Fault = Fault("Filesystem revision too high", 20);
const SHORT: Fault = Fault(
    "Attempt to read block from filesystem resulted in short read",
    36,
);
/// A superblock that was asked for with another size of blocks than it has.
pub(super) const UNEXPECTED: Fault = Fault("Filesystem has unexpected block size", 34);
pub(super) const NO_INODE: Fault = Fault("Illegal inode number", 1);
pub(super) const NO_IMAGE: Fault = Fault("Wrong magic number for Ext2 Image Header", 16);
pub(super) const CORRUPT: Fault = Fault("The ext2 superblock is corrupt", 60);
const FEATURES: Fault = Fault("Filesystem has unsupported feature(s)", 67);
const READ_ONLY: Fault = Fault("Filesystem has unsupported read-only feature(s)", 68);
const DESCRIPTOR: Fault = Fault("Block group descriptor size incorrect", 145);
pub(super) const SUM: Fault = Fault("Superblock checksum does not match superblock", 152);
const SUM_TYPE: Fault = Fault("Unknown checksum algorithm", 153);
const INODE: Fault = Fault("Inode checksum does not match inode", 1);
const JOURNAL_ONLY: Fault = Fault("Operation not supported on an external journal", 1);
const NO_TABLE: Fault = Fault("A block group is missing an inode table", 1);
pub(super) const BAD_TABLE: Fault = Fault("Corrupt group descriptor: bad block for inode table", 1);
/// A block bitmap that cannot be read, and one that is damaged.
const BLOCKS: [Fault; 2] = [
    Fault("Can't read a block bitmap", 30),
    Fault("Block bitmap checksum does not match bitmap", 156),
];
const INODES: [Fault; 2] = [
    Fault("Can't read an inode bitmap", 28),
    Fault("Inode bitmap checksum does not match bitmap", 147),
];

// Incompatible features.
pub(super) const FILETYPE: usize = 1 << 1;
pub(super) const NEEDS_RECOVERY: usize = 1 << 2;
pub(super) const JOURNAL_DEVICE: usize = 1 << 3;
pub(super) const META_BG: usize = 1 << 4;
pub(super) const EXTENTS: usize = 1 << 6;
pub(super) const FLEX: usize = 1 << 9;
pub(super) const WIDE: usize = 1 << 7;
pub(super) const MMP: usize = 1 << 8;
pub(super) const SEED: usize = 1 << 13;
pub(super) const LARGE_FOLDERS: usize = 1 << 14;
/// Large values of attributes have inodes of their own.
pub(super) const EA_INODES: usize = 1 << 10;
/// Small files lie in their inodes.
pub(super) const INLINE_DATA: usize = 1 << 15;
pub(super) const ENCRYPT: usize = 1 << 16;
pub(super) const CASEFOLD: usize = 1 << 17;
/// The incompatible features whose images can be read: these, ea_inode,
/// large_dir, inline_data, and encrypt.
const READABLE: usize = FILETYPE
    | META_BG
    | WIDE
    | MMP
    | SEED
    | CASEFOLD
    | NEEDS_RECOVERY
    | EXTENTS
    | FLEX
    | 7 << 14
    | 1 << 10;
// Features that only stop writers.
pub(super) const SPARSE: usize = 1;
pub(super) const LARGE_FILE: usize = 1 << 1;
pub(super) const HUGE_FILE: usize = 1 << 3;
pub(super) const GROUP_SUMS: usize = 1 << 4;
/// Directories have more links than fit into the count.
pub(super) const MANY_FOLDERS: usize = 1 << 5;
/// Inodes keep room for more fields.
pub(super) const EXTRA_SIZE: usize = 1 << 6;
pub(super) const BIGALLOC: usize = 1 << 9;
pub(super) const METADATA_SUMS: usize = 1 << 10;
/// Files count what each user, group, and project has.
pub(super) const QUOTA: usize = 1 << 8;
pub(super) const PROJECT: usize = 1 << 13;
/// Files can use the same blocks, and nothing may be written.
pub(super) const SHARED_BLOCKS: usize = 1 << 14;
/// Files can have checksums of all that they hold, which lie behind their ends.
pub(super) const VERITY: usize = 1 << 15;
/// The file that lists orphans may hold some.
pub(super) const ORPHANS: usize = 1 << 16;
/// Those among them that a writer may leave alone: these, large_file,
/// huge_file, dir_nlink, extra_isize, quota, read-only, project, shared_blocks,
/// verity, and orphan_present.
const WRITABLE: usize = SPARSE
    | GROUP_SUMS
    | BIGALLOC
    | METADATA_SUMS
    | 1 << 1
    | 1 << 3
    | 3 << 5
    | 1 << 8
    | 7 << 12
    | 3 << 15;
// Compatible features.
pub(super) const JOURNAL: usize = 1 << 2;
pub(super) const ATTRIBUTE_BLOCKS: usize = 1 << 3;
pub(super) const RESIZE: usize = 1 << 4;
pub(super) const INDEXES: usize = 1 << 5;
pub(super) const SNAPSHOTS: usize = 1 << 8;
pub(super) const SPARSE_2: usize = 1 << 9;
pub(super) const FAST_COMMIT: usize = 1 << 10;
pub(super) const STABLE_INODES: usize = 1 << 11;
pub(super) const ORPHAN_FILE: usize = 1 << 12;

/// Flags of a group: its inodes, or its blocks, were never used, so that the
/// bitmap holds nothing yet.
pub(super) const INODES_UNUSED: usize = 1;
pub(super) const BLOCKS_UNUSED: usize = 2;
pub(super) const TABLE_ZEROED: usize = 4;

// Flags of an inode.
/// A directory whose names are the same in capitals and small letters.
pub(super) const FOLDS_CASE: usize = 1 << 30;
/// What it holds is encrypted, or its names are.
pub(super) const ENCRYPTED: usize = 1 << 11;
/// A file with checksums of all that it holds, which lie behind its end.
pub(super) const VERIFIED: usize = 1 << 20;
/// An inode that holds the value of an attribute.
pub(super) const HOLDS_VALUE: usize = 1 << 21;
/// What a file holds lies in its inode.
pub(super) const INLINE: usize = 1 << 28;

/// What a node of a tree of extents begins with.
pub(super) const EXTENT_NODE: usize = 0xf30a;

/// How far to go with an image that is damaged or not understood.
#[derive(Clone, Copy, Default)]
pub(super) struct How {
    /// Read on when checksums are wrong.
    pub unchecked: bool,
    /// Accept features that are not known.
    pub any: bool,
    /// Accept a journal that has a device to itself.
    pub journal: bool,
}

/// What the descriptor of a block group says.
pub(super) struct Group {
    pub block_map: usize,
    pub inode_map: usize,
    pub table: usize,
    /// Free blocks, or free clusters.
    pub free_blocks: usize,
    pub free_inodes: usize,
    pub directories: usize,
    /// Inodes at the end of the table that were never used.
    pub unused: usize,
    pub flags: usize,
    pub sum: usize,
    /// The checksum it should have, when descriptors have one.
    pub expected: Option<usize>,
    pub block_map_sum: usize,
    pub inode_map_sum: usize,
}
impl Group {
    /// Whether a flag is set, and the descriptor is sound enough to say so.
    pub(super) fn says(&self, flag: usize) -> bool {
        self.expected == Some(self.sum) && self.flags & flag != 0
    }
}

/// The copies of the superblock and the descriptors that a group holds.
#[derive(Default)]
pub(super) struct Copies {
    pub superblock: Option<usize>,
    /// The first block of descriptors, and how many there are.
    pub descriptors: Option<(usize, usize)>,
    /// Whether they are those of one meta group alone.
    pub single: bool,
    /// Blocks that follow them, kept for growth.
    pub reserved: usize,
}

impl Disk {
    pub(super) fn open(f: &mut File, how: How) -> Result<Self> {
        let mut disk = Self::of(read(f, 1024, 1024)?, how)?;
        disk.hold(f)?;
        Ok(disk)
    }
    /// Find out how long the device is. Every group has two bitmaps and a table of
    /// inodes, so that a number of groups that the device has no room for is wrong,
    /// and would take much memory. The start of a large volume that was copied can
    /// still be read.
    pub(super) fn hold(&mut self, f: &File) -> Result<()> {
        self.held = held(f, self.size, self.blocks)?;
        if self.count > 1 << 20 && self.count.saturating_mul(self.table + 2) > self.held {
            return Err(CORRUPT.into());
        }
        Ok(())
    }
    /// What a superblock says, before anything is known of the device.
    pub(super) fn of(sb: Vec<u8>, how: How) -> Result<Self> {
        if word(&sb, 56) != 0xef53 {
            return Err(MAGIC.into());
        }
        let (incompat, restrict) = (long(&sb, 96), long(&sb, 100));
        if restrict & METADATA_SUMS != 0 && !how.unchecked {
            if sb[0x175] != 1 {
                return Err(SUM_TYPE.into());
            }
            if superblock_sum(&sb) != long(&sb, 1020) {
                return Err(SUM.into());
            }
        }
        if long(&sb, 76) > 1 {
            return Err(REVISION.into());
        }
        let seed = seed_of(&sb);
        let mut disk = Self {
            held: 0,
            size: 1024,
            blocks: long(&sb, 4),
            first: long(&sb, 20),
            per: long(&sb, 32),
            ipg: long(&sb, 40),
            table: 0,
            count: 0,
            desc: 32,
            ratio: 1,
            seed,
            unchecked: how.unchecked,
            staged: BTreeMap::new(),
            copied: BTreeMap::new(),
            given: None,
            saved: None,
            kept: Kept::default(),
            odd: Default::default(),
            sb,
        };
        disk.known(how)?;
        disk.measure(how.journal && incompat & JOURNAL_DEVICE != 0)?;
        Ok(disk)
    }
    /// Refuse a feature that a reader must know.
    pub(super) fn known(&self, how: How) -> Result<()> {
        let journal = self.incompat() & JOURNAL_DEVICE != 0 && how.journal;
        if self.incompat() & !READABLE != 0 && !how.any && !journal {
            return Err(FEATURES.into());
        }
        Ok(())
    }
    /// Work out the size of everything, and refuse what cannot be true.
    fn measure(&mut self, journal: bool) -> Result<()> {
        let corrupt = || -> Error { CORRUPT.into() };
        let log = long(&self.sb, 24);
        if log > 6 {
            return Err(corrupt());
        }
        self.size = 1024 << log;
        if self.incompat() & WIDE != 0 {
            self.blocks |= long(&self.sb, 0x150) << 32;
            self.desc = word(&self.sb, 0xfe);
            if !self.desc.is_power_of_two() || !(64..=1024).contains(&self.desc) {
                return Err(DESCRIPTOR.into());
            }
        }
        self.table = (self.inode_bytes() * self.ipg).div_ceil(self.size);
        if journal {
            return Ok(());
        }
        // mke2fs(8): a cluster holds at most 256 MiB.
        let cluster = long(&self.sb, 28);
        if self.restrict() & BIGALLOC != 0 {
            if !(log..=18).contains(&cluster) {
                return Err(corrupt());
            }
            self.ratio = 1 << (cluster - log);
        } else if cluster != log {
            return Err(corrupt());
        }
        let clusters = long(&self.sb, 36);
        let node = self.inode_bytes();
        if self.per == 0
            || !clusters.is_multiple_of(8)
            || clusters > 8 * self.size
            || clusters * self.ratio != self.per
            || !(1..=8 * self.size).contains(&self.ipg)
            || !node.is_power_of_two()
            || !(128..=self.size).contains(&node)
            || long(&self.sb, 0x174) & 255 > 31
            || self.blocks <= self.first
            || self
                .blocks
                .checked_mul(self.size)
                .is_none_or(|n| n > i64::MAX as usize)
        {
            return Err(corrupt());
        }
        self.count = (self.blocks - self.first).div_ceil(self.per);
        if self.count.checked_mul(self.ipg) != Some(long(&self.sb, 0)) {
            return Err(corrupt());
        }
        Ok(())
    }
    pub(super) fn compat(&self) -> usize {
        long(&self.sb, 92)
    }
    pub(super) fn incompat(&self) -> usize {
        long(&self.sb, 96)
    }
    pub(super) fn restrict(&self) -> usize {
        long(&self.sb, 100)
    }
    /// Refuse a feature that only a reader may pass over.
    pub(super) fn writable(&self) -> Result<()> {
        if self.restrict() & !WRITABLE != 0 {
            return Err(READ_ONLY.into());
        }
        Ok(())
    }
    pub(super) fn has_sums(&self) -> bool {
        self.restrict() & METADATA_SUMS != 0
    }
    /// Whether a metadata checksum counts, so that a wrong one is a fault.
    pub(super) fn verifies(&self) -> bool {
        self.has_sums() && !self.unchecked
    }
    pub(super) fn inode_bytes(&self) -> usize {
        if long(&self.sb, 76) == 0 {
            128
        } else {
            word(&self.sb, 88)
        }
    }
    /// A number of the superblock whose upper half lies apart, and counts only
    /// where blocks have 64 bits.
    pub(super) fn wide(&self, low: usize, high: usize) -> usize {
        let high = if self.incompat() & WIDE != 0 {
            long(&self.sb, high)
        } else {
            0
        };
        long(&self.sb, low) | high << 32
    }
    /// Where the superblock of a group goes, if it holds one. The first block
    /// is never used where it holds 1024 bytes.
    pub(super) fn start(&self, g: usize) -> usize {
        self.base(g) + usize::from(g == 0 && self.first == 0 && self.size == 1024)
    }
    /// The blocks of descriptors that follow each superblock, unless a meta
    /// group keeps its own.
    fn together(&self) -> usize {
        if self.incompat() & META_BG != 0 {
            long(&self.sb, 0x104)
        } else {
            (self.count * self.desc).div_ceil(self.size)
        }
    }
    pub(super) fn copies(&self, g: usize) -> Copies {
        let each = self.size / self.desc;
        let (backup, start) = (self.backup(g), self.start(g));
        let mut copies = Copies {
            superblock: backup.then_some(start),
            ..Copies::default()
        };
        let together = self.together();
        if g / each < together {
            if backup {
                copies.descriptors = Some((start + 1, together));
                copies.reserved = word(&self.sb, 206);
            }
        } else if [0, 1, each - 1].contains(&(g % each)) {
            copies.descriptors = Some((start + usize::from(backup), 1));
            copies.single = true;
        }
        copies
    }
    /// The position of a descriptor in the image.
    pub(super) fn descriptor_offset(&self, g: usize) -> usize {
        let each = self.size / self.desc;
        let block = if g / each < self.together() {
            self.start(0) + 1 + g / each
        } else {
            let leader = g - g % each;
            self.start(leader) + usize::from(self.backup(leader))
        };
        block * self.size + g % each * self.desc
    }
    /// Make sure that the image reaches to the last of its descriptors.
    pub(super) fn complete(&self, f: &mut File) -> Result<()> {
        if self.count > 0 && self.given.is_none() {
            let at = self.descriptor_offset(self.count - 1);
            read(f, at - at % self.size, self.size)?;
        }
        Ok(())
    }
    pub(super) fn group(&self, f: &mut File, g: usize) -> Result<Group> {
        if let Some(table) = &self.given {
            return Ok(self.described(g, &table[g * self.desc..][..self.desc]));
        }
        let at = self.descriptor_offset(g);
        self.kept
            .part(f, self.size, at, self.desc, |d| self.described(g, d))
    }
    /// What the bytes of a descriptor say.
    pub(super) fn described(&self, g: usize, d: &[u8]) -> Group {
        Group {
            expected: self.group_sum(g, d),
            ..self.unproved(d)
        }
    }
    /// The same, but for the checksum, which takes the most time.
    pub(super) fn unproved(&self, d: &[u8]) -> Group {
        let address = |low, high| {
            long(d, low)
                | if self.desc >= 64 {
                    long(d, high) << 32
                } else {
                    0
                }
        };
        let number = |low, high| {
            word(d, low)
                | if self.desc >= 64 {
                    word(d, high) << 16
                } else {
                    0
                }
        };
        Group {
            block_map: address(0, 32),
            inode_map: address(4, 36),
            table: address(8, 40),
            free_blocks: number(12, 44),
            free_inodes: number(14, 46),
            directories: number(16, 48),
            unused: number(28, 50),
            flags: word(d, 18),
            sum: word(d, 30),
            expected: None,
            block_map_sum: number(24, 56),
            inode_map_sum: number(26, 58),
        }
    }
    /// The checksum that a descriptor should have, when descriptors have one.
    pub(super) fn group_sum(&self, g: usize, d: &[u8]) -> Option<usize> {
        if self.has_sums() {
            Some(group_sum(self.seed, g, d))
        } else if self.restrict() & GROUP_SUMS != 0 {
            Some(group_sum_16(&self.sb[104..120], g, d))
        } else {
            None
        }
    }
    /// How many blocks a file can have, by how its inode leads to them.
    pub(super) fn reach(&self, inode: &[u8]) -> usize {
        let per = self.size / 4;
        if super::files::has_extents(inode) {
            u32::MAX as usize
        } else {
            12 + per + per.pow(2) + per.pow(3)
        }
    }
    /// The blocks of a group, the last of which may be cut short.
    pub(super) fn span(&self, g: usize) -> std::ops::Range<usize> {
        let base = self.base(g);
        base..(base + self.per).min(self.blocks)
    }
    /// The bitmap of blocks, one bit for a cluster.
    pub(super) fn block_map(&self, f: &mut File, g: usize, group: &Group) -> Result<Vec<u8>> {
        if !group.says(BLOCKS_UNUSED) {
            let bytes = self.per / self.ratio / 8;
            let saved = self.saved.as_ref().map(|saved| saved.block_maps);
            let at = (g, group.block_map, saved);
            return self.map_at(f, at, bytes, group.block_map_sum, BLOCKS);
        }
        // Only what the group needs for itself is in use.
        let mut map = vec![0; self.size];
        let span = self.span(g);
        let copies = self.copies(g);
        let (first, count) = copies.descriptors.unwrap_or_default();
        for (first, count) in [
            (
                copies.superblock.unwrap_or_default(),
                copies.superblock.iter().len(),
            ),
            (first, count + copies.reserved),
            (group.block_map, 1),
            (group.inode_map, 1),
            (group.table, self.table),
        ] {
            let used = first.max(span.start)..first.saturating_add(count).min(span.end);
            if !used.is_empty() {
                let last = (used.end - 1 - span.start) / self.ratio;
                for cluster in (used.start - span.start) / self.ratio..=last {
                    mark(&mut map, cluster);
                }
            }
        }
        Ok(map)
    }
    pub(super) fn inode_map(&self, f: &mut File, g: usize, group: &Group) -> Result<Vec<u8>> {
        if group.says(INODES_UNUSED) {
            return Ok(vec![0; self.size]);
        }
        let bytes = self.ipg / 8;
        let saved = self.saved.as_ref().map(|saved| saved.inode_maps);
        let at = (g, group.inode_map, saved);
        self.map_at(f, at, bytes, group.inode_map_sum, INODES)
    }
    /// Whether what a group keeps in these blocks can lie there: in the group
    /// itself, unless groups share the room for it.
    pub(super) fn places(&self, g: usize, first: usize, count: usize) -> bool {
        let room = if self.incompat() & FLEX != 0 {
            self.first..self.blocks
        } else {
            self.span(g)
        };
        first != 0 && first >= room.start && first.saturating_add(count) <= room.end
    }
    fn map_at(
        &self,
        f: &mut File,
        (g, block, saved): (usize, usize, Option<usize>),
        bytes: usize,
        sum: usize,
        [unread, wrong]: [Fault; 2],
    ) -> Result<Vec<u8>> {
        // The original takes every bit for free where there is no bitmap.
        if !self.places(g, block, 1) {
            return Err(unread.into());
        }
        let map = match saved {
            None => self.block(f, block),
            Some(at) => read(f, at + g * bytes, bytes),
        };
        let mut map = map.map_err(|_| Error::from(unread))?;
        map.resize(self.size, u8::MAX);
        let mask = if self.desc >= 64 { u32::MAX } else { 0xffff };
        if self.verifies() && (crc32c(self.seed, &map[..bytes]) & mask) as usize != sum {
            return Err(wrong.into());
        }
        Ok(map)
    }
    pub(super) fn block(&self, f: &mut File, n: usize) -> Result<Vec<u8>> {
        if n >= self.blocks {
            return Err(bad());
        }
        if let Some(block) = self.staged.get(&n) {
            return Ok(block.clone());
        }
        let origin = self.origin(n);
        if let Some(saved) = self.saved.as_ref().filter(|_| origin == n) {
            let data = saved.data.as_ref().ok_or(SHORT)?;
            return read(&mut data.try_clone()?, n * self.size, self.size);
        }
        read(f, origin * self.size, self.size)
    }
    /// Where the image holds what a block will hold.
    pub(super) fn origin(&self, n: usize) -> usize {
        match self.copied.range(..=n).next_back() {
            Some((&at, &(from, count))) if n < at + count => from + n - at,
            _ => n,
        }
    }
    pub(super) fn inode_offset(&self, f: &mut File, n: usize) -> Result<usize> {
        if self.count == 0 {
            return Err(JOURNAL_ONLY.into());
        }
        if n == 0 || n > long(&self.sb, 0) {
            return Err(NO_INODE.into());
        }
        let g = (n - 1) / self.ipg;
        let table = self.group(f, g)?.table;
        if table == 0 {
            return Err(NO_TABLE.into());
        }
        if !self.places(g, table, self.table) {
            return Err(BAD_TABLE.into());
        }
        Ok(table * self.size + (n - 1) % self.ipg * self.inode_bytes())
    }
    pub(super) fn inode(&self, f: &mut File, n: usize) -> Result<Vec<u8>> {
        let pos = self.inode_offset(f, n)?;
        let inode = self.part(f, pos / self.size, pos % self.size, self.inode_bytes())?;
        self.check_inode(n, &inode)?;
        Ok(inode)
    }
    /// So many bytes of a block, from one of its bytes on. Those of the next one are often in
    /// the same block, which is then not read again.
    pub(super) fn part(&self, f: &mut File, n: usize, at: usize, len: usize) -> Result<Vec<u8>> {
        if n < self.blocks && !self.staged.contains_key(&n) {
            let origin = self.origin(n);
            if self.saved.is_none() || origin != n {
                let place = origin * self.size + at;
                return self.kept.part(f, self.size, place, len, <[u8]>::to_vec);
            }
        }
        let mut block = self.block(f, n)?;
        block.truncate(at + len);
        block.drain(..at);
        Ok(block)
    }
    /// The state that the checksums of what belongs to an inode start from.
    pub(super) fn inode_seed(&self, n: usize, inode: &[u8]) -> u32 {
        crc32c(
            crc32c(self.seed, &(n as u32).to_le_bytes()),
            &inode[100..104],
        )
    }
    pub(super) fn check_inode(&self, n: usize, inode: &[u8]) -> Result<()> {
        // An inode that was never used has no checksum.
        if !self.verifies() || self.odd.contains(&n) || inode.iter().all(|&b| b == 0) {
            return Ok(());
        }
        if inode_sum(self.seed, n, inode) == stored_sum(inode) {
            Ok(())
        } else {
            Err(INODE.into())
        }
    }
}
/// The blocks of metadata that were read last, by their numbers. Nothing counts any more once
/// something was written, wherever that was.
#[derive(Clone, Default)]
pub(super) struct Kept(RefCell<Held>);
#[derive(Clone, Default)]
struct Held {
    written: usize,
    next: usize,
    blocks: Vec<(usize, Vec<u8>)>,
}
impl Kept {
    fn part<T>(
        &self,
        f: &mut File,
        size: usize,
        at: usize,
        len: usize,
        act: impl FnOnce(&[u8]) -> T,
    ) -> Result<T> {
        let mut held = self.0.borrow_mut();
        let written = crate::moved()[1];
        if held.written != written {
            held.written = written;
            held.blocks.clear();
        }
        let (n, first) = (at / size, at % size);
        let known = held.blocks.iter().position(|&(k, _)| k == n);
        let slot = match known {
            _ if first + len > size => None,
            None => {
                let next = held.next % 4;
                let mut data = match held.blocks.len() {
                    4 => held.blocks.swap_remove(next).1,
                    _ => Vec::new(),
                };
                data.resize(size, 0);
                // At the end of an image there can be less than a block.
                let read = read_into(f, n * size, &mut data).is_ok();
                read.then(|| {
                    held.next += 1;
                    held.blocks.push((n, data));
                    held.blocks.len() - 1
                })
            }
            known => known,
        };
        Ok(match slot {
            Some(slot) => act(&held.blocks[slot].1[first..first + len]),
            None => act(&read(f, at, len)?),
        })
    }
}
/// How many blocks a file or a device really has, whatever its superblock says,
/// or what that says where the system does not tell.
pub(super) fn held(f: &File, size: usize, blocks: usize) -> Result<usize> {
    Ok(match bu_probe::size(f)? as usize {
        0 => blocks,
        bytes => bytes.div_ceil(size),
    })
}
impl Disk {
    /// How many blocks an inode says it has, whatever unit it counts in.
    pub(super) fn held(&self, inode: &[u8]) -> usize {
        let high = if self.restrict() & HUGE_FILE != 0 {
            word(inode, 0x74)
        } else {
            0
        };
        let count = long(inode, 28) | high << 32;
        if self.whole_blocks(inode) {
            count
        } else {
            count / (self.size / 512)
        }
    }
    /// Whether an inode counts blocks, and not sectors of 512 bytes.
    pub(super) fn whole_blocks(&self, inode: &[u8]) -> bool {
        self.restrict() & HUGE_FILE != 0 && long(inode, 32) & 0x4_0000 != 0
    }
}
/// The number that the checksums of metadata start from.
pub(super) fn seed_of(sb: &[u8]) -> u32 {
    if long(sb, 96) & SEED != 0 {
        long(sb, 0x270) as u32
    } else {
        crc32c(u32::MAX, &sb[104..120])
    }
}
/// The checksum that a superblock should carry.
pub(super) fn superblock_sum(sb: &[u8]) -> usize {
    crc32c(u32::MAX, &sb[..1020]) as usize
}
/// The checksum that an inode carries. A small one has room for half of it.
pub(super) fn stored_sum(inode: &[u8]) -> usize {
    let high = if inode.len() > 128 && word(inode, 128) >= 4 {
        word(inode, 0x82)
    } else {
        0
    };
    word(inode, 0x7c) | high << 16
}

#[test]
fn groups_that_the_device_has_no_room_for_are_not_believed() {
    let (mut f, _, _) = super::check::tests::volume("groups");
    let open = |f: &mut File, groups: usize| {
        // One inode for each group, and eight blocks.
        for (at, value) in [(0, groups), (4, 8 * groups + 1), (32, 8), (36, 8), (40, 1)] {
            write(f, 1024 + at, &(value as u32).to_le_bytes()).unwrap();
        }
        Disk::open(f, How::default()).map(|disk| disk.count).ok()
    };
    assert_eq!(open(&mut f, 1 << 20), Some(1 << 20));
    assert_eq!(open(&mut f, 1 << 24), None);
}
