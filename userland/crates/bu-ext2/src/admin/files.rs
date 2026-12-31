//! What the inodes of ext2, ext3, and ext4 hold: their blocks, by pointers or
//! extents or inside the inode, the entries of directories, and extended
//! attributes. From the kernel.org ext4 documentation.
use super::layout::*;
use super::*;
use crate::crc::crc32c;
use std::collections::BTreeSet;

const EXTENTS: usize = 0x8_0000;
const HASHED: usize = 0x1000;
const INLINE: usize = 0x1000_0000;
const ENCRYPTED: usize = 0x800;
pub(super) const ATTRIBUTES: usize = 0xea02_0000;

/// How much of a file is read at once.
const MOST: usize = 256 << 10;

const EXTENT_HEADER: Fault = Fault("Corrupt extent header", 1);
const EXTENT_INDEX: Fault = Fault("Corrupt extent index", 1);
const EXTENT: Fault = Fault("Corrupt extent", 1);
const EXTENT_SUM: Fault = Fault("Extent block checksum does not match extent block", 1);
const NAME_LENGTH: Fault = Fault("Extended attribute has an invalid name length", 1);
const VALUE_LENGTH: Fault = Fault("Extended attribute has an invalid value length", 1);
const VALUE_OFFSET: Fault = Fault("Extended attribute has an invalid value offset", 1);
const NO_REST: Fault = Fault("The attribute with the rest of the file is missing", 1);
const DIRECTORY: Fault = Fault("EXT2 directory corrupted", 1);
const DIRECTORY_SUM: Fault = Fault("Directory block checksum does not match directory block", 1);

/// What an inode uses a block for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Use {
    /// The file's block with this number, counted from zero.
    Data(usize),
    /// A block of pointers, this many steps above the data.
    Pointers(usize),
    /// A node of the tree of extents, this many steps below the root.
    Node(usize),
}
/// The way through the blocks of one inode.
struct Walk<'a> {
    found: &'a mut Vec<Run>,
    /// How many blocks there were so far.
    total: usize,
    /// The blocks of pointers and the nodes, which lead to nothing twice.
    seen: BTreeSet<usize>,
    /// The first block of the file that the next extent may hold.
    next: usize,
}
/// Blocks that follow each other in the image and in the file.
#[derive(Clone, Copy)]
pub(super) struct Run {
    pub place: Use,
    pub block: usize,
    pub count: usize,
    /// Allocated and never written, so that it reads as zeros.
    pub unwritten: bool,
}
pub(super) struct Entry {
    pub inode: usize,
    pub name: Vec<u8>,
    pub length: usize,
    pub kind: u8,
    pub removed: bool,
    /// The checksum of the block, when that is all this entry holds.
    pub sum: Option<usize>,
}

pub(super) fn mode(inode: &[u8]) -> usize {
    word(inode, 0)
}
pub(super) fn is_directory(inode: &[u8]) -> bool {
    mode(inode) >> 12 == 4
}
pub(super) fn length(inode: &[u8]) -> usize {
    let high = if mode(inode) >> 12 == 8 {
        long(inode, 108)
    } else {
        0
    };
    long(inode, 4) | high << 32
}
pub(super) fn has_extents(inode: &[u8]) -> bool {
    long(inode, 32) & EXTENTS != 0
}
pub(super) fn is_inline(inode: &[u8]) -> bool {
    long(inode, 32) & INLINE != 0
}
pub(super) fn is_encrypted(inode: &[u8]) -> bool {
    long(inode, 32) & ENCRYPTED != 0
}
/// Attributes that did not fit into the inode have a block of their own.
pub(super) fn attribute_block(inode: &[u8]) -> usize {
    long(inode, 104) | word(inode, 118) << 32
}
/// How much of an inode past its first 128 bytes is in use.
pub(super) fn extra(inode: &[u8]) -> Result<usize> {
    let extra = if inode.len() > 128 {
        word(inode, 128)
    } else {
        0
    };
    if 128 + extra > inode.len() {
        return Err(bad());
    }
    Ok(extra)
}

impl Disk {
    /// The target of a symbolic link that is short enough to replace the
    /// pointers.
    pub(super) fn fast_link<'a>(&self, inode: &'a [u8]) -> Option<&'a [u8]> {
        let len = long(inode, 4);
        let sectors = if attribute_block(inode) == 0 {
            0
        } else {
            self.ratio * self.size / 512
        };
        // The blocks of long attributes count for the link as well, and nothing here says how
        // many those are.
        let bare = if self.incompat() & EA_INODES != 0 {
            len < 60
        } else {
            len <= 60 && long(inode, 28) == sectors
        };
        (mode(inode) >> 12 == 10 && !is_inline(inode) && !has_extents(inode) && bare)
            .then(|| &inode[40..40 + len])
    }
    /// Every block the inode uses, each block of pointers and each node before
    /// what it points at.
    pub(super) fn map(&self, f: &mut File, n: usize, inode: &[u8]) -> Result<Vec<Run>> {
        let mut found = Vec::new();
        self.walk(f, n, inode, &mut found)?;
        Ok(found)
    }
    /// The same, which leaves in `found` what comes before a damaged place.
    pub(super) fn walk(
        &self,
        f: &mut File,
        n: usize,
        inode: &[u8],
        found: &mut Vec<Run>,
    ) -> Result<()> {
        if matches!(mode(inode) >> 12, 1 | 2 | 6 | 12)
            || is_inline(inode)
            || self.fast_link(inode).is_some()
        {
            return Ok(());
        }
        let mut walk = Walk {
            found,
            total: 0,
            seen: BTreeSet::new(),
            next: 0,
        };
        if has_extents(inode) {
            let seed = self.inode_seed(n, inode);
            return self.extents(f, &inode[40..100], seed, None, &mut walk);
        }
        for i in 0..12 {
            self.follow(f, long(inode, 40 + i * 4), 0, i, &mut walk)?;
        }
        let per = self.size / 4;
        let mut first = 12;
        for depth in 1..4 {
            let block = long(inode, 84 + depth * 4);
            self.follow(f, block, depth, first, &mut walk)?;
            first += per.pow(depth as u32);
        }
        Ok(())
    }
    /// A file cannot use more blocks than there are, and no block of pointers
    /// twice, unless a damaged pointer leads back to where others went.
    fn note(&self, walk: &mut Walk, run: Run) -> Result<()> {
        walk.total = walk.total.saturating_add(run.count);
        if run.block == 0
            || run.block.saturating_add(run.count) > self.blocks
            || walk.total > self.blocks
            || !matches!(run.place, Use::Data(_)) && !walk.seen.insert(run.block)
        {
            return Err(bad());
        }
        walk.found.push(run);
        Ok(())
    }
    fn follow(
        &self,
        f: &mut File,
        block: usize,
        depth: usize,
        first: usize,
        walk: &mut Walk,
    ) -> Result<()> {
        if block == 0 {
            return Ok(());
        }
        let mut run = Run {
            place: Use::Data(first),
            block,
            count: 1,
            unwritten: false,
        };
        if depth == 0 {
            match walk.found.last_mut() {
                Some(last)
                    if last.block + last.count == block
                        && block < self.blocks
                        && matches!(last.place, Use::Data(n) if n + last.count == first) =>
                {
                    last.count += 1;
                    walk.total += 1;
                    return Ok(());
                }
                _ => return self.note(walk, run),
            }
        }
        run.place = Use::Pointers(depth);
        self.note(walk, run)?;
        let span = (self.size / 4).pow(depth as u32 - 1);
        for (i, pointer) in self.block(f, block)?.chunks_exact(4).enumerate() {
            let first = first + i * span;
            self.follow(f, long(pointer, 0), depth - 1, first, walk)?;
        }
        Ok(())
    }
    /// Follow a node of the tree of extents. `below` holds its depth and its
    /// distance from the root, which has neither.
    fn extents(
        &self,
        f: &mut File,
        node: &[u8],
        seed: u32,
        below: Option<(usize, usize)>,
        walk: &mut Walk,
    ) -> Result<()> {
        let (count, room, depth) = (word(node, 2), word(node, 4), word(node, 6));
        // A block ends with a checksum after the last entry it has room for.
        let end = 12 + 12 * room;
        let level = below.map_or(0, |(_, level)| level);
        if word(node, 0) != EXTENT_NODE
            || count > room
            || end > node.len()
            || below.map_or(depth > 5, |(expected, _)| depth != expected)
        {
            return Err(EXTENT_HEADER.into());
        }
        if below.is_some()
            && self.verifies()
            && (end + 4 > node.len() || crc32c(seed, &node[..end]) as usize != long(node, end))
        {
            return Err(EXTENT_SUM.into());
        }
        for entry in node[12..].chunks_exact(12).take(count) {
            // What is left of the file lies behind all that came before, also
            // in the nodes beside this one.
            let first = long(entry, 0);
            if first < walk.next {
                return Err(if depth == 0 { EXTENT } else { EXTENT_INDEX }.into());
            }
            if depth > 0 {
                let block = long(entry, 4) | word(entry, 8) << 32;
                let run = Run {
                    place: Use::Node(level),
                    block,
                    count: 1,
                    unwritten: false,
                };
                self.note(walk, run).map_err(|_| EXTENT_INDEX)?;
                let child = self.block(f, block)?;
                self.extents(f, &child, seed, Some((depth - 1, level + 1)), walk)?;
                continue;
            }
            // More than 32768 stands for an extent that was never written.
            let length = word(entry, 4);
            let unwritten = length > 0x8000;
            let count = if unwritten { length - 0x8000 } else { length };
            let run = Run {
                place: Use::Data(first),
                block: long(entry, 8) | word(entry, 6) << 32,
                count,
                unwritten,
            };
            if count == 0 {
                return Err(EXTENT.into());
            }
            self.note(walk, run).map_err(|_| EXTENT)?;
            walk.next = first + count;
        }
        Ok(())
    }
    /// The blocks that are damaged on the device. Inode 1 holds them, so that
    /// nothing else does.
    pub(super) fn bad_blocks(&self, f: &mut File) -> Result<Vec<Run>> {
        let inode = self.inode(f, 1)?;
        let mut runs = self.map(f, 1, &inode)?;
        runs.retain(|run| matches!(run.place, Use::Data(_)));
        if runs.iter().map(|run| run.count).sum::<usize>() > self.held {
            return Err(bad());
        }
        Ok(runs)
    }
    /// Read a block of a file. `left` counts down from the blocks of the image,
    /// because one that holds more leads to some of them again and again.
    fn data(&self, f: &mut File, block: usize, left: &mut usize) -> Result<Vec<u8>> {
        *left = left.checked_sub(1).ok_or_else(bad)?;
        self.block(f, block)
    }
    /// The data that an inode holds in place of pointers, and in an attribute
    /// when that is not room enough.
    pub(super) fn inline(&self, inode: &[u8]) -> Result<Vec<u8>> {
        let mut data = inode[40..100].to_vec();
        match self
            .inner_attributes(inode)?
            .into_iter()
            .find(|a| a.name == b"system.data")
        {
            Some(more) => data.extend(more.value),
            None if length(inode) > data.len() => return Err(NO_REST.into()),
            None => {}
        }
        Ok(data)
    }
    /// Read blocks that follow each other, when all of them come from the image as they are.
    fn all_plain(&self, f: &mut File, first: usize, count: usize, data: &mut Vec<u8>) -> bool {
        let plain = count > 1
            && self.saved.is_none()
            && self.copied.is_empty()
            && self.staged.range(first..first + count).next().is_none()
            && first + count <= self.blocks;
        if plain {
            data.resize(count * self.size, 0);
        }
        plain && read_into(f, first * self.size, data).is_ok()
    }
    /// The bytes of a file up to the end of its last block, with a hole as
    /// nothing and its length.
    pub(super) fn contents(
        &self,
        f: &mut File,
        n: usize,
        inode: &[u8],
        mut sink: impl FnMut(Option<&[u8]>, usize) -> Result<()>,
    ) -> Result<()> {
        if let Some(target) = self.fast_link(inode) {
            return sink(Some(target), target.len());
        }
        if matches!(mode(inode) >> 12, 1 | 2 | 6 | 12) {
            return Ok(());
        }
        let size = length(inode);
        let mut at = 0;
        if is_inline(inode) {
            let data = self.inline(inode)?;
            at = data.len().min(size);
            sink(Some(&data[..at]), at)?;
        }
        let (mut left, mut data) = (self.held, Vec::new());
        for run in self.map(f, n, inode)? {
            let Use::Data(first) = run.place else {
                continue;
            };
            if run.unwritten {
                continue;
            }
            let mut i = 0;
            while i < run.count {
                let start = (first + i) * self.size;
                if start >= size {
                    break;
                }
                if start > at {
                    sink(None, start - at)?;
                }
                let most = (MOST / self.size).min(run.count - i);
                let want = most.min((size - start).div_ceil(self.size));
                // One after the other, where something is wrong with one of them.
                let count = match left.checked_sub(want) {
                    Some(rest) if self.all_plain(f, run.block + i, want, &mut data) => {
                        left = rest;
                        want
                    }
                    _ => {
                        data = self.data(f, run.block + i, &mut left)?;
                        1
                    }
                };
                let n = (size - start).min(count * self.size);
                sink(Some(&data[..n]), n)?;
                at = start + n;
                i += count;
            }
        }
        if at < size {
            sink(None, size - at)?;
        }
        Ok(())
    }

    /// The entries of a directory: those in use, those whose inode number is
    /// zero, and with `removed` those a later removal left between them.
    pub(super) fn entries(&self, f: &mut File, n: usize, removed: bool) -> Result<Vec<Entry>> {
        let mut result = Vec::new();
        self.gather(f, n, removed, &mut result)?;
        Ok(result)
    }
    /// Add the entries of a directory to `result`, up to the first that is
    /// damaged.
    pub(super) fn gather(
        &self,
        f: &mut File,
        n: usize,
        removed: bool,
        result: &mut Vec<Entry>,
    ) -> Result<()> {
        let inode = self.inode(f, n)?;
        self.gather_of(f, (n, &inode), removed, result)
    }
    /// `gather`, for a caller that has read the directory's inode.
    pub(super) fn gather_of(
        &self,
        f: &mut File,
        (n, inode): (usize, &[u8]),
        removed: bool,
        result: &mut Vec<Entry>,
    ) -> Result<()> {
        if !is_directory(inode) {
            return Err(Error::other("Ext2 inode is not a directory "));
        }
        if is_inline(inode) {
            // The number of the parent stands for the first two entries.
            for (name, inode) in [(&b"."[..], n), (b"..", long(inode, 40))] {
                result.push(Entry {
                    inode,
                    name: name.to_vec(),
                    length: 12,
                    kind: 0,
                    removed: false,
                    sum: None,
                });
            }
            let size = length(&inode);
            let small = inode[40..100].get(4..size.min(60)).ok_or(DIRECTORY)?;
            self.listed(small, removed, result)?;
            if size > 60 {
                let data = self.inline(&inode)?;
                self.listed(data.get(60..size).ok_or(DIRECTORY)?, removed, result)?;
            }
            return Ok(());
        }
        let seed = self.inode_seed(n, &inode);
        let mut next = 0;
        let mut left = self.held;
        for run in self.map(f, n, &inode)? {
            let Use::Data(first) = run.place else {
                continue;
            };
            if first != next {
                return Err(bad());
            }
            next += run.count;
            for i in 0..run.count {
                let block = self.data(f, run.block + i, &mut left)?;
                let hashed = long(&inode, 32) & HASHED != 0;
                self.check_entries(&block, seed, hashed)?;
                self.listed(&block, removed, result)?;
            }
        }
        Ok(())
    }
    /// The checksum that a block of entries ends with, inside an entry that
    /// no inode can have.
    fn tail(&self, block: &[u8]) -> Option<usize> {
        let tail = block.len().checked_sub(12)?;
        (self.has_sums()
            && block.len() == self.size
            && long(block, tail) == 0
            && long(block, tail + 4) == 0xde00_000c)
            .then(|| long(block, tail + 8))
    }
    pub(super) fn check_entries(&self, block: &[u8], seed: u32, hashed: bool) -> Result<()> {
        if !self.verifies() {
            return Ok(());
        }
        let tail = self.tail(block);
        // The first block of an index can keep the end that it had as one of names.
        let sound =
            if tail.is_some_and(|sum| crc32c(seed, &block[..self.size - 12]) as usize == sum) {
                true
            } else if hashed {
                // A block of the index: the pairs of hash and block begin behind
                // one empty entry, or in the root behind "." and "..".
                let at = if word(block, 4) == self.size { 8 } else { 32 };
                let (room, count) = (word(block, at), word(block, at + 2));
                let tail = at + room * 8;
                count <= room && tail + 8 <= self.size && {
                    let state = crc32c(seed, &block[..at + count * 8]);
                    let state = crc32c(crc32c(state, &block[tail..tail + 4]), &[0; 4]);
                    state as usize == long(block, tail + 4)
                }
            } else {
                false
            };
        if sound {
            Ok(())
        } else {
            Err(DIRECTORY_SUM.into())
        }
    }
    pub(super) fn listed(&self, b: &[u8], removed: bool, result: &mut Vec<Entry>) -> Result<()> {
        let tail = self.tail(b);
        let entry = |i: usize, end: usize| {
            if i + 8 > end {
                return None;
            }
            // A length of 65536 does not fit.
            let length = match word(b, i + 4) {
                0 | 65535 if self.size == 65536 => 65536,
                length => length,
            };
            let name = b[i + 6] as usize;
            (length >= 8 + name && length.is_multiple_of(4) && i + length <= end).then(|| Entry {
                inode: long(b, i),
                name: b[i + 8..i + 8 + name].to_vec(),
                length,
                kind: b[i + 7],
                removed: false,
                sum: None,
            })
        };
        let mut i = 0;
        while i < b.len() {
            if tail.is_some() && i + 12 == b.len() {
                result.push(Entry {
                    inode: 0,
                    name: Vec::new(),
                    length: 12,
                    kind: 0,
                    removed: false,
                    sum: tail,
                });
                break;
            }
            let live = entry(i, b.len()).ok_or(DIRECTORY)?;
            let end = i + live.length;
            let mut gap = i + (8 + live.name.len()).next_multiple_of(4);
            result.push(live);
            // What follows is no entry from the first bytes that cannot be
            // one, as in the index of a large directory.
            while let Some(old) = entry(gap, end).filter(|old| {
                removed && !old.name.is_empty() && (1..=long(&self.sb, 0)).contains(&old.inode)
            }) {
                gap += (8 + old.name.len()).next_multiple_of(4);
                result.push(Entry {
                    removed: true,
                    ..old
                });
            }
            i = end;
        }
        Ok(())
    }
    pub(super) fn find(&self, f: &mut File, dir: usize, name: &[u8]) -> Result<Option<usize>> {
        let mut entries = self.entries(f, dir, false)?.into_iter();
        Ok(entries
            .find(|e| e.inode != 0 && e.name == name)
            .map(|e| e.inode))
    }
    /// The path of a directory, followed upward through its "..". A name that
    /// its parent does not hold is shown as three question marks.
    pub(super) fn path(&self, f: &mut File, dir: usize) -> Result<Vec<u8>> {
        let mut names = Vec::new();
        let mut seen = BTreeSet::new();
        let mut n = dir;
        while n != 2 && seen.insert(n) {
            let Some(parent) = self.find(f, n, b"..").ok().flatten() else {
                names.push(b"???".to_vec());
                break;
            };
            let above = self.entries(f, parent, false).unwrap_or_default();
            names.push(
                above
                    .into_iter()
                    .find(|e| e.inode == n && e.name != b"." && e.name != b"..")
                    .map_or_else(|| b"???".to_vec(), |e| e.name),
            );
            n = parent;
        }
        if names.is_empty() {
            return Ok(b"/".to_vec());
        }
        let mut path = Vec::new();
        for name in names.iter().rev() {
            path.push(b'/');
            path.extend_from_slice(name);
        }
        Ok(path)
    }
    /// Visit every inode that something links to, or every other one, in order, until
    /// the answer is false. The inodes that a group says it never used are passed over. What
    /// is damaged is reported for `cmd`, and the rest goes on.
    pub(super) fn each(
        &self,
        f: &mut File,
        (cmd, linked): (&str, bool),
        mut visit: impl FnMut(&mut File, usize, &[u8]) -> Result<bool>,
    ) -> Result<()> {
        let damaged = |g: usize, e: &Error| {
            let text = reason(e);
            writeln!(bu_sys::messages(), "{cmd}: the inodes of group {g}: {text}")
        };
        let bytes = self.inode_bytes();
        let mut several = Vec::new();
        for g in 0..self.count {
            let group = self.group(f, g)?;
            if group.says(INODES_UNUSED) {
                continue;
            }
            let used = if group.expected == Some(group.sum) {
                self.ipg.saturating_sub(group.unused)
            } else {
                self.ipg
            };
            if used == 0 {
                continue;
            }
            let table = match self.inode_offset(f, g * self.ipg + 1) {
                Ok(at) => at / self.size,
                Err(e) => {
                    damaged(g, &e)?;
                    continue;
                }
            };
            // Many blocks are read at a time where each is where it belongs.
            let plain = self.saved.is_none() && self.copied.is_empty() && self.staged.is_empty();
            let count = (used * bytes).div_ceil(self.size);
            for i in 0..count {
                if plain && i % 32 == 0 {
                    let many = 32.min(count - i);
                    several.resize(many * self.size, 0);
                    let sound = table + i + many <= self.blocks
                        && read_into(f, (table + i) * self.size, &mut several).is_ok();
                    if !sound {
                        several.clear();
                    }
                }
                let one;
                let at = i % 32 * self.size;
                let block = if let Some(block) = several.get(at..at + self.size) {
                    block
                } else {
                    match self.block(f, table + i) {
                        Ok(block) => {
                            one = block;
                            &one[..]
                        }
                        Err(e) => {
                            damaged(g, &e)?;
                            break;
                        }
                    }
                };
                for (k, inode) in block.chunks_exact(bytes).enumerate() {
                    let n = i * (self.size / bytes) + k;
                    if n >= used {
                        break;
                    }
                    let n = g * self.ipg + n + 1;
                    if let Err(e) = self.check_inode(n, inode) {
                        writeln!(bu_sys::messages(), "{cmd}: inode <{n}>: {}", reason(&e))?;
                    } else if (word(inode, 26) != 0) == linked && !visit(f, n, inode)? {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }
}

/// An extended attribute. One whose value has an inode of its own shows how
/// long that is, and not what it holds.
pub(super) struct Attribute {
    pub name: Vec<u8>,
    pub value: Vec<u8>,
    pub size: usize,
    /// The inode with the value, or zero.
    pub inode: usize,
}
/// Read the entries that begin at `at`, with values that are counted from
/// `base`, and refuse those that do not fit.
pub(super) fn attributes(
    data: &[u8],
    mut at: usize,
    base: usize,
) -> std::result::Result<Vec<Attribute>, Fault> {
    let mut found = Vec::new();
    while long(data.get(at..at + 4).ok_or(NAME_LENGTH)?, 0) != 0 {
        let entry = data.get(at..at + 16).ok_or(NAME_LENGTH)?;
        let (name, size) = (entry[0] as usize, long(entry, 8));
        let prefix = match entry[1] {
            1 => "user.",
            2 => "system.posix_acl_access",
            3 => "system.posix_acl_default",
            4 => "trusted.",
            6 => "security.",
            7 => "system.",
            8 => "system.richacl",
            10 => "gnu.",
            _ => "",
        };
        let mut full = prefix.as_bytes().to_vec();
        full.extend_from_slice(data.get(at + 16..at + 16 + name).ok_or(NAME_LENGTH)?);
        let start = base + word(entry, 2);
        let value = if long(entry, 4) != 0 || size == 0 {
            Vec::new()
        } else {
            if size > data.len() {
                return Err(VALUE_LENGTH);
            }
            data.get(start..start + size).ok_or(VALUE_OFFSET)?.to_vec()
        };
        found.push(Attribute {
            name: full,
            value,
            size,
            inode: long(entry, 4),
        });
        at += (16 + name).next_multiple_of(4);
    }
    Ok(found)
}
impl Disk {
    /// The value of an attribute that has an inode of its own.
    pub(super) fn value(&self, f: &mut File, n: usize, size: usize) -> Result<Vec<u8>> {
        let inode = self.inode(f, n)?;
        if size > 1 << 24 || length(&inode) != size {
            return Err(bad());
        }
        let mut value = Vec::with_capacity(size);
        self.contents(f, n, &inode, |data, n| {
            match data {
                Some(data) => value.extend_from_slice(data),
                None => value.resize(value.len() + n, 0),
            }
            Ok(())
        })?;
        Ok(value)
    }
    /// The attributes that lie behind the fields of a large inode, when it has
    /// any.
    fn inner_attributes(&self, inode: &[u8]) -> Result<Vec<Attribute>> {
        let at = 128 + extra(inode)?;
        if inode.len() == 128 || at + 8 > inode.len() || long(inode, at) != ATTRIBUTES {
            return Ok(Vec::new());
        }
        Ok(attributes(inode, at + 4, at + 4)?)
    }
    /// All attributes of an inode, or none where the inode or the block that
    /// holds some of them is damaged.
    pub(super) fn attributes(&self, f: &mut File, inode: &[u8]) -> Result<Vec<Attribute>> {
        let none = Ok(Vec::new());
        let Ok(mut found) = self.inner_attributes(inode) else {
            return none;
        };
        let at = attribute_block(inode);
        if at == 0 {
            return Ok(found);
        }
        let Ok(block) = self.block(f, at) else {
            return none;
        };
        if long(&block, 0) != ATTRIBUTES {
            return none;
        }
        if self.verifies() {
            let state = crc32c(self.seed, &(at as u64).to_le_bytes());
            let state = crc32c(crc32c(state, &block[..16]), &[0; 4]);
            if crc32c(state, &block[20..]) as usize != long(&block, 16) {
                return none;
            }
        }
        found.extend(attributes(&block, 32, 0).unwrap_or_default());
        Ok(found)
    }
}

#[test]
fn damaged_extents_are_refused() {
    let (mut f, _, _) = super::check::tests::volume("extents");
    let disk = Disk::open(&mut f, How::default()).unwrap();
    let header = |count, room, depth| {
        let mut b = vec![0; 12];
        for (at, value) in [(0, 0xf30a), (2, count), (4, room), (6, depth)] {
            put(&mut b, at, value);
        }
        b
    };
    let mut size = |leaves: [usize; 2], second: usize, count: usize| {
        let mut inode = vec![0; 128];
        put(&mut inode, 0, 0o100644);
        put32(&mut inode, 4, 8 * 1024);
        put32(&mut inode, 32, EXTENTS);
        let mut root = header(2, 4, 1);
        for (i, (leaf, first)) in leaves.into_iter().zip([0, second]).enumerate() {
            root.resize(24 + 12 * i, 0);
            put32(&mut root, 12 + 12 * i, first);
            put32(&mut root, 16 + 12 * i, leaf);
            let mut node = header(1, 84, 0);
            node.resize(24, 0);
            put32(&mut node, 12, first);
            put(&mut node, 16, count);
            put32(&mut node, 20, 3500 + 100 * i);
            write(&mut f, leaf * 1024, &node).unwrap();
        }
        inode[40..40 + root.len()].copy_from_slice(&root);
        let mut size = 0;
        disk.contents(&mut f, 12, &inode, |_, n| {
            size += n;
            Ok(())
        })
        .map(|_| size)
        .ok()
    };
    assert_eq!(size([3400, 3401], 4, 4), Some(8192));
    // The first leaf goes on into the second.
    assert_eq!(size([3400, 3401], 4, 5), None);
    // Both entries lead to one leaf.
    assert_eq!(size([3400, 3400], 4, 4), None);
}
#[test]
fn a_file_is_no_larger_than_its_image() {
    let (mut f, node, _) = super::check::tests::volume("held");
    let mut disk = Disk::open(&mut f, How::default()).unwrap();
    let inode = read(&mut f, node, 128).unwrap();
    let mut whole = |disk: &Disk| disk.contents(&mut f, 12, &inode, |_, _| Ok(())).is_ok();
    assert!(whole(&disk));
    disk.held = 1;
    assert!(!whole(&disk));
}
#[test]
fn an_inline_file_with_damaged_attributes_is_refused() {
    let (mut f, _, _) = super::check::tests::volume("inline");
    let disk = Disk::open(&mut f, How::default()).unwrap();
    let mut inode = vec![b's'; 256];
    put(&mut inode, 0, 0o100644);
    put32(&mut inode, 4, 101);
    put32(&mut inode, 32, INLINE);
    put(&mut inode, 128, 32);
    put32(&mut inode, 160, ATTRIBUTES);
    inode[164..204].fill(0);
    inode[164..166].copy_from_slice(&[4, 7]);
    put(&mut inode, 166, 40);
    put32(&mut inode, 172, 41);
    inode[180..184].copy_from_slice(b"data");
    assert_eq!(disk.inline(&inode).unwrap(), [b's'; 101]);
    for (at, byte) in [(164, 255), (167, 1), (173, 1), (180, b'x'), (163, 0)] {
        let mut inode = inode.clone();
        inode[at] = byte;
        assert!(disk.inline(&inode).is_err(), "{at}");
    }
}
#[test]
fn a_bitmap_without_a_place_is_refused() {
    let (mut f, _, _) = super::check::tests::volume("bitmap");
    let disk = Disk::open(&mut f, How::default()).unwrap();
    let mut group = disk.group(&mut f, 0).unwrap();
    assert!(disk.block_map(&mut f, 0, &group).is_ok());
    group.block_map = 0;
    assert!(disk.block_map(&mut f, 0, &group).is_err());
}
