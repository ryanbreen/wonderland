//! Checksums of all metadata, given to a volume that had none, taken away, or made to
//! start from another number, as tune2fs does. From the kernel.org ext4 documentation.
use super::super::files::{attribute_block, is_directory, is_inline, mode, Use, ATTRIBUTES};
use super::super::htree::{Way, ALL, NODE, ROOT};
use super::super::layout::*;
use super::super::*;
use super::edit::{refuse, Editor};
use super::folders::{entry, TAIL, TAIL_KIND};
use super::volume::Volume;
use crate::crc::{crc32c, inode_sum};

/// How much of a table of inodes is read at once.
pub(super) const STEP: usize = 1 << 20;

/// What a survey of all inodes finds.
#[derive(Default)]
pub(super) struct Found {
    /// Directories with blocks.
    folders: Vec<usize>,
    /// Blocks of attributes, which many inodes can share.
    attributes: Vec<usize>,
}
/// The volume as it was, for what still has the checksums of then.
fn old_state(ed: &Editor<'_>) -> Disk {
    Disk {
        staged: Default::default(),
        copied: Default::default(),
        ..ed.v.disk.clone()
    }
}
/// Whether an inode has blocks that count. Those of a file that was deleted may be in use
/// by another one.
pub(super) fn lives(inode: &[u8]) -> bool {
    mode(inode) != 0 && word(inode, 26) != 0
}
/// A block of names with room for a checksum at its end, which takes the place of an entry
/// without a name. Nothing means that there is no room.
fn with_tail(b: &[u8]) -> Option<Vec<u8>> {
    let end = b.len() - TAIL;
    let (mut at, mut last) = (0, 0);
    while let Some((_, length, _)) = entry(b, at) {
        (last, at) = (at, at + length);
    }
    if at != b.len() {
        return None;
    }
    let mut b = b.to_vec();
    if long(&b, end) == 0 && long(&b, end + 4) == TAIL_KIND {
        return (last == end).then_some(b);
    }
    let own = if long(&b, last) == 0 {
        // All of it can go.
        if last == end {
            0
        } else {
            12
        }
    } else {
        (8 + usize::from(b[last + 6])).next_multiple_of(4)
    };
    if last + own > end {
        return None;
    }
    if last < end {
        put(&mut b, last + 4, end - last & 0xffff);
    }
    b[end..].fill(0);
    put32(&mut b, end + 4, TAIL_KIND);
    Some(b)
}

impl Volume<'_> {
    /// How many inodes of a group can hold something. The others were never used.
    pub(super) fn ever_used(&self, g: usize) -> usize {
        let group = self.group(g);
        if group.expected.is_none() {
            self.disk.ipg
        } else if group.says(INODES_UNUSED) {
            0
        } else {
            self.disk.ipg.saturating_sub(group.unused)
        }
    }
    /// Go through the inodes that were ever used. `act` can change each, and says whether it
    /// did. What was staged stays that, and the rest is written.
    fn each_inode(
        &mut self,
        mut act: impl FnMut(&mut Self, usize, &mut [u8]) -> Result<bool>,
    ) -> Result<()> {
        let (ipg, bytes, size) = (self.disk.ipg, self.disk.inode_bytes(), self.disk.size);
        let mut data = Vec::new();
        for g in 0..self.count() {
            let group = self.group(g);
            let count = (self.ever_used(g) * bytes).div_ceil(size);
            let step = STEP / size;
            for from in (0..count).step_by(step) {
                let blocks = step.min(count - from);
                self.run_into(group.table + from, blocks, &mut data)?;
                for i in 0..blocks {
                    let first = (from + i) * size / bytes;
                    let mut changed = false;
                    for (k, inode) in data[i * size..(i + 1) * size]
                        .chunks_exact_mut(bytes)
                        .enumerate()
                    {
                        let n = g * ipg + first + k + 1;
                        // Those that are reserved have checksums also when they are empty.
                        if n < self.first_inode() || inode.iter().any(|&b| b != 0) {
                            changed |= act(self, n, inode)?;
                        }
                    }
                    if changed {
                        let block = &data[i * size..(i + 1) * size];
                        self.put(group.table + from + i, block.to_vec())?;
                    }
                }
            }
        }
        Ok(())
    }
    /// Write a block now, unless a change of it waits for the others.
    fn put(&mut self, at: usize, block: Vec<u8>) -> Result<()> {
        if self.disk.staged.contains_key(&at) {
            self.stage(at, block);
            return Ok(());
        }
        self.keep([at..at + 1])?;
        write(self.f, at * self.disk.size, &block)
    }
    /// The blocks of an index, the root first, in a directory that has one.
    fn index_nodes(&mut self, blocks: &[usize]) -> Result<Vec<usize>> {
        let root = self.block(blocks[0])?;
        let (levels, mut way) = (root[30], Way::new(blocks));
        let mut nodes = vec![blocks[0]];
        let mut open = vec![(root, ROOT, levels, ALL)];
        while let Some((b, at, below, range)) = open.pop() {
            if below == 0 {
                continue;
            }
            for lead in way.leads(&b, at, range)? {
                nodes.push(lead.place);
                open.push((self.block(lead.place)?, NODE, below - 1, lead.range));
            }
        }
        Ok(nodes)
    }
    /// Change by one how many pairs each block of an index has room for. The answer says
    /// whether all pairs still have some.
    fn limit_index(&mut self, blocks: &[usize], sums: bool) -> Result<bool> {
        let mut new = Vec::new();
        for (i, node) in self.index_nodes(blocks)?.into_iter().enumerate() {
            let at = if i == 0 { ROOT } else { NODE };
            let mut b = self.block(node)?;
            let limit = (b.len() - at) / 8 - usize::from(sums);
            if word(&b, at + 2) > limit {
                return Ok(false);
            }
            put(&mut b, at, limit);
            if sums {
                b[at + limit * 8..].fill(0);
            }
            new.push((node, b));
        }
        for (node, b) in new {
            self.stage(node, b);
        }
        Ok(true)
    }
    /// Have a directory be one that the checksums fit in. Some get more blocks, which the
    /// answer says.
    fn fit_folder(&mut self, n: usize) -> Result<bool> {
        if is_inline(&self.inode(n)?) || self.has_room(n)? {
            return Ok(false);
        }
        self.pack_folder(n)?;
        if !self.has_room(n)? {
            return refuse(format!(
                "the directory with the inode {n} has no room for checksums"
            ));
        }
        Ok(true)
    }
    /// Whether each block of a directory has room for a checksum. An index gets it here.
    fn has_room(&mut self, n: usize) -> Result<bool> {
        let inode = self.inode(n)?;
        let damaged = || {
            refuse(format!(
                "the directory with the inode {n} is damaged: run e2fsck first"
            ))
        };
        let Some(blocks) = self.blocks_of(n, &inode).filter(|b| !b.is_empty()) else {
            return damaged();
        };
        let indexed = self.is_indexed(&inode);
        let nodes = if indexed {
            let root = self.block(blocks[0])?;
            if self.root_flaw(n, &root).is_some() {
                return damaged();
            }
            match self.index_nodes(&blocks) {
                Ok(nodes) => nodes,
                Err(_) => return damaged(),
            }
        } else {
            Vec::new()
        };
        for at in blocks.iter().filter(|at| !nodes.contains(at)) {
            let b = self.block(*at)?;
            if with_tail(&b).is_none() {
                return Ok(false);
            }
        }
        Ok(!indexed || self.limit_index(&blocks, true)?)
    }
}

impl Editor<'_> {
    /// Look at everything that has a checksum, or will have one. What has a wrong one now
    /// would get a right one, and nobody would see any more that it is damaged.
    pub(super) fn survey(&mut self) -> Result<Found> {
        self.load()?;
        let old = old_state(self);
        let mut found = Found::default();
        let wrong = |n: usize| refuse(format!("inode {n} is damaged: run e2fsck first"));
        self.v.each_inode(|v, n, inode| {
            if inode.iter().all(|&b| b == 0) {
                return Ok(false);
            }
            if old.check_inode(n, inode).is_err() {
                return wrong(n).map(|()| false);
            }
            if !lives(inode) {
                return Ok(false);
            }
            let folder = is_directory(inode);
            let Ok(runs) = old.map(v.f, n, inode) else {
                return wrong(n).map(|()| false);
            };
            for run in &runs {
                let own = matches!(run.place, Use::Node(_)) || folder;
                if own
                    && v.blocks.within(run.block..run.block + run.count)
                        != [run.block..run.block + run.count]
                {
                    return wrong(n).map(|()| false);
                }
            }
            if folder && !is_inline(inode) {
                let seed = old.inode_seed(n, inode);
                let hashed = v.is_indexed(inode);
                for at in v.data_blocks(inode, n)? {
                    let b = v.block(at)?;
                    if old.check_entries(&b, seed, hashed).is_err() {
                        return wrong(n).map(|()| false);
                    }
                }
                found.folders.push(n);
            }
            let at = attribute_block(inode);
            if at != 0 {
                let b = v.block(at)?;
                let sound = long(&b, 0) == ATTRIBUTES
                    && (!old.has_sums() || v.attribute_sum(at, &b) == long(&b, 16));
                if !sound || !v.blocks.has(at) {
                    return wrong(n).map(|()| false);
                }
                found.attributes.push(at);
            }
            Ok(false)
        })?;
        found.attributes.sort_unstable();
        found.attributes.dedup();
        Ok(found)
    }
    /// Have no directory be one with an index.
    pub(super) fn flatten(&mut self, found: &Found) -> Result<()> {
        for &n in &found.folders {
            let flags = long(&self.v.inode(n)?, 32);
            if flags & 0x1000 != 0 {
                self.v
                    .edit_inode(n, |inode| put32(inode, 32, flags & !0x1000))?;
                self.v.flatten(n)?;
            }
        }
        Ok(())
    }
    /// Give the bitmaps new checksums, once the superblock says from where they start.
    pub(super) fn sum_maps(&mut self, old: &Disk) -> Result<()> {
        let v = &mut self.v;
        for g in 0..v.count() {
            let group = old.group(v.f, g)?;
            let maps = [
                (
                    group.says(BLOCKS_UNUSED),
                    old.per / old.ratio / 8,
                    old.block_map(v.f, g, &group)?,
                ),
                (
                    group.says(INODES_UNUSED),
                    old.ipg / 8,
                    old.inode_map(v.f, g, &group)?,
                ),
            ];
            let seed = v.disk.seed;
            let on = v.disk.has_sums();
            let [blocks, inodes] = maps.map(|(unused, bytes, map)| {
                if unused || !on {
                    0
                } else {
                    crc32c(seed, &map[..bytes]) as usize
                }
            });
            v.describe(g, |d| {
                d.block_map_sum(blocks);
                d.inode_map_sum(inodes);
            });
        }
        Ok(())
    }
    /// Make the directories fit to have checksums, or to have none. The answer says whether
    /// some have other blocks from now on.
    pub(super) fn fit_folders(&mut self, found: &Found) -> Result<bool> {
        let mut moved = false;
        for &n in &found.folders {
            if self.v.disk.has_sums() {
                moved |= self.v.fit_folder(n)?;
                continue;
            }
            let inode = self.v.inode(n)?;
            if !is_inline(&inode) && self.v.is_indexed(&inode) {
                if let Some(blocks) = self.v.blocks_of(n, &inode) {
                    self.v.limit_index(&blocks, false)?;
                }
            }
        }
        Ok(moved)
    }
    /// Give all inodes and all that they lead to new checksums. This is written at once: a
    /// volume without checksums does not look at them, and one that has them says that it
    /// has none until this is done.
    pub(super) fn sum_inodes(&mut self, found: &Found, had: bool) -> Result<()> {
        let v = &mut self.v;
        v.is_ours()?;
        if had {
            v.do_without_sums()?;
        }
        for &at in &found.attributes {
            let mut b = v.block(at)?;
            let sum = v.attribute_sum(at, &b);
            put32(&mut b, 16, sum);
            v.put(at, b)?;
        }
        v.each_inode(|v, n, inode| {
            let seed = v.seed(n, inode);
            if lives(inode) {
                let runs = v.disk.map(v.f, n, inode)?;
                for run in runs.iter().filter(|run| matches!(run.place, Use::Node(_))) {
                    let mut node = v.block(run.block)?;
                    let end = 12 + 12 * word(&node, 4);
                    let sum = crc32c(seed, &node[..end]) as usize;
                    put32(&mut node, end, sum);
                    v.put(run.block, node)?;
                }
                if is_directory(inode) && !is_inline(inode) {
                    v.sum_folder(n, inode, seed)?;
                }
            }
            let sum = inode_sum(v.disk.seed, n, inode);
            put(inode, 0x7c, sum & 0xffff);
            if inode.len() > 128 && word(inode, 128) >= 4 {
                put(inode, 0x82, sum >> 16);
            }
            Ok(true)
        })?;
        settle(v.f)
    }
}
impl Volume<'_> {
    /// Have the superblock say that nothing has a checksum, until the volume is written. If
    /// that is cut short, some of them are the old ones, and others the new ones.
    fn do_without_sums(&mut self) -> Result<()> {
        // Then nothing says either which inodes were never used.
        let bytes = self.disk.inode_bytes();
        let zeros = vec![0; STEP];
        for g in 0..self.count() {
            let group = self.group(g);
            if group.says(TABLE_ZEROED) {
                continue;
            }
            let start = group.table * self.disk.size + self.ever_used(g) * bytes;
            let end = group.table * self.disk.size + self.disk.ipg * bytes;
            self.keep([start / self.disk.size..end.div_ceil(self.disk.size)])?;
            for at in (start..end).step_by(STEP) {
                write(self.f, at, &zeros[..STEP.min(end - at)])?;
            }
            self.describe(g, |d| d.set(TABLE_ZEROED));
        }
        settle(self.f)?;
        let mut sb = self.disk.sb.clone();
        let restrict = long(&sb, 100) & !(METADATA_SUMS | GROUP_SUMS);
        put32(&mut sb, 100, restrict);
        let incompat = long(&sb, 96) & !SEED;
        put32(&mut sb, 96, incompat);
        put32(&mut sb, 1020, 0);
        self.meanwhile = Some(sb);
        self.write_marked()
    }
    fn sum_folder(&mut self, n: usize, inode: &[u8], seed: u32) -> Result<()> {
        let blocks = self.data_blocks(inode, n)?;
        let nodes = if self.is_indexed(inode) {
            self.index_nodes(&blocks)?
        } else {
            Vec::new()
        };
        for at in blocks {
            let b = self.block(at)?;
            let b = if nodes.contains(&at) {
                b
            } else {
                with_tail(&b).ok_or_else(bad)?
            };
            let b = self.with_sum(b, seed);
            self.put(at, b)?;
        }
        Ok(())
    }
}

#[test]
fn a_checksum_gets_the_room_that_no_name_needs() {
    let block = |lengths: &[(usize, usize)]| {
        let (mut b, mut at) = (vec![0; 1024], 0);
        for &(length, name) in lengths {
            put32(&mut b, at, usize::from(name > 0) * 12);
            put(&mut b, at + 4, length);
            b[at + 6] = name as u8;
            at += length;
        }
        b
    };
    let last = |b: &[u8]| {
        let (mut at, mut last) = (0, 0);
        while let Some((_, length, _)) = entry(b, at) {
            (last, at) = (at, at + length);
        }
        (last, at)
    };
    for (lengths, fits) in [
        (&[(1024, 3)][..], true),
        (&[(1024, 0)], true),
        (&[(772, 200), (252, 230)], true),
        (&[(772, 200), (252, 233)], false),
        (&[(1012, 200), (12, 0)], true),
        (&[(1012, 200), (12, 4)], false),
    ] {
        let new = with_tail(&block(lengths));
        assert_eq!(new.is_some(), fits, "{lengths:?}");
        if let Some(new) = new {
            assert_eq!(last(&new), (1012, 1024), "{lengths:?}");
            assert_eq!(with_tail(&new).as_ref(), Some(&new));
        }
    }
}
