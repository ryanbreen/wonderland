//! Files that were open when they lost their last name, or whose end was being
//! cut off, when the system stopped. The superblock begins a chain of them that
//! goes on in their time of deletion, and ext4 can list them in a file: see
//! "Orphan file" in the kernel.org ext4 documentation.
use super::super::files::{
    attribute_block, has_extents, is_directory, is_inline, length, mode, Use, ATTRIBUTES,
};
use super::super::layout::*;
use super::super::*;
use super::volume::Volume;
use crate::crc::crc32c;
use std::collections::BTreeSet;

const TAIL: usize = 0x0b10_ca04;

/// What a block of the list of orphans looks like.
pub(super) enum List {
    Sound(Vec<usize>),
    Damaged,
}

impl Volume<'_> {
    /// Whether the inode that the superblock names for the list of orphans can
    /// be that. A file of something else that takes its place would be lost.
    pub fn orphan_file_fits(&mut self) -> Result<bool> {
        let Some(n) = self.orphan_file() else {
            return Ok(true);
        };
        let inode = self.inode(n)?;
        if word(&inode, 26) == 0 {
            return Ok(true);
        }
        let first = self.disk.map(self.f, n, &inode).ok().and_then(|runs| {
            let mut runs = runs.into_iter();
            runs.find(|run| run.place == Use::Data(0))
        });
        let Some(first) = first.filter(|_| mode(&inode) >> 12 == 8) else {
            return Ok(false);
        };
        let block = self.block(first.block)?;
        Ok(long(&block, block.len() - 8) == TAIL)
    }
    /// Read a block of the file that lists orphans.
    pub fn orphan_list(&mut self, n: usize, inode: &[u8], at: usize) -> Result<List> {
        let block = self.block(at)?;
        let end = block.len() - 8;
        let seed = crc32c(self.seed(n, inode), &(at as u64).to_le_bytes());
        if long(&block, end) != TAIL
            || self.disk.has_sums() && crc32c(seed, &block[..end]) as usize != long(&block, end + 4)
        {
            return Ok(List::Damaged);
        }
        let list = block[..end].chunks_exact(4).map(|e| long(e, 0));
        Ok(List::Sound(list.filter(|&n| n != 0).collect()))
    }
    /// All that the file lists.
    pub fn all_orphans(&mut self, n: usize) -> Result<Vec<usize>> {
        let inode = self.inode(n)?;
        let mut all = Vec::new();
        for run in self.disk.map(self.f, n, &inode)? {
            if !matches!(run.place, Use::Data(_)) {
                continue;
            }
            for at in run.block..run.block + run.count {
                match self.orphan_list(n, &inode, at)? {
                    List::Sound(list) => all.extend(list),
                    List::Damaged => return Err(bad()),
                }
            }
        }
        Ok(all)
    }
    /// Whether a block of that file lists nothing, and is as `empty_list` writes it.
    pub fn is_empty_list(&mut self, n: usize, inode: &[u8], at: usize) -> Result<bool> {
        let list = self.orphan_list(n, inode, at)?;
        let block = self.block(at)?;
        let unused = !self.disk.has_sums() && long(&block, block.len() - 4) != 0;
        Ok(matches!(list, List::Sound(list) if list.is_empty()) && !unused)
    }
    /// Empty a block of that file.
    pub fn empty_list(&mut self, n: usize, inode: &[u8], at: usize) {
        let mut block = vec![0; self.disk.size];
        let end = block.len() - 8;
        put32(&mut block, end, TAIL);
        if self.disk.has_sums() {
            let seed = crc32c(self.seed(n, inode), &(at as u64).to_le_bytes());
            let sum = crc32c(seed, &block[..end]);
            put32(&mut block, end + 4, sum as usize);
        }
        self.stage(at, block);
    }
    /// Finish what was begun with the orphans. The answer says whether the volume
    /// needs a check, because one of them cannot be dealt with alone. Then none
    /// of them is touched.
    pub fn orphans(&mut self) -> Result<bool> {
        let head = long(&self.disk.sb, 0xe8);
        let present = self.disk.restrict() & ORPHANS != 0;
        if self.looks() || head == 0 && !present || word(&self.disk.sb, 58) & 2 != 0 {
            return Ok(false);
        }
        if present && self.orphan_file().is_none() {
            // This has the check say why it runs.
            let state = word(&self.disk.sb, 58) & !1;
            put(&mut self.disk.sb, 58, state);
        }
        let mut said = Vec::new();
        let (table, changed) = (self.table.clone(), self.changed.clone());
        let sb = self.disk.sb.clone();
        let done = match self.settle_orphans(None, &mut said) {
            Ok(done) => done,
            // An answer that could not be given ends the check.
            Err(e) if e.kind() == io::ErrorKind::Other || Fault::of(&e).is_some() => false,
            Err(e) => return Err(e),
        };
        if !done {
            // Nothing was staged before.
            self.disk.staged.clear();
            (self.table, self.changed, self.disk.sb) = (table, changed, sb);
            if let Some(n) = said
                .pop()
                .filter(|text: &String| text.starts_with("Illegal"))
            {
                self.note(&n)?;
                self.tally.repaired = true;
                put32(&mut self.disk.sb, 0xe8, 0);
            }
            return Ok(true);
        }
        // What the files of quota count changed with them.
        let recount = !said.is_empty() && self.disk.restrict() & QUOTA != 0;
        for text in said {
            self.note(&text)?;
        }
        Ok(recount)
    }
    /// Finish what was begun with the orphans, or with `some` of them where something else does
    /// that with the others, and have the lists be empty.
    pub(super) fn settle_orphans(
        &mut self,
        some: Option<&BTreeSet<usize>>,
        said: &mut Vec<String>,
    ) -> Result<bool> {
        let present = self.disk.restrict() & ORPHANS != 0;
        let is_asked = |n| some.is_none_or(|some| some.contains(&n));
        let mut seen = BTreeSet::new();
        let mut next = long(&self.disk.sb, 0xe8);
        while next != 0 {
            if next < self.first_inode() || next > self.inodes() {
                said.push(format!("Illegal orphaned inode {next} in superblock."));
                return Ok(false);
            }
            if !seen.insert(next) {
                return Ok(false);
            }
            let inode = self.inode(next)?;
            self.disk.check_inode(next, &inode)?;
            let n = next;
            next = long(&inode, 20);
            if is_asked(n) && !self.settle_orphan(n, inode, said)? {
                return Ok(false);
            }
        }
        put32(&mut self.disk.sb, 0xe8, 0);
        if let Some(n) = self.orphan_file().filter(|_| present) {
            if n < self.first_inode() || n > self.inodes() {
                return Ok(false);
            }
            let list = self.inode(n)?;
            self.disk.check_inode(n, &list)?;
            for run in self.disk.map(self.f, n, &list)? {
                let Use::Data(_) = run.place else {
                    continue;
                };
                for at in run.block..run.block + run.count {
                    let List::Sound(orphans) = self.orphan_list(n, &list, at)? else {
                        return Ok(false);
                    };
                    if orphans.is_empty() {
                        continue;
                    }
                    for orphan in orphans {
                        if orphan < self.first_inode()
                            || orphan > self.inodes()
                            || orphan == n
                            || !seen.insert(orphan)
                        {
                            return Ok(false);
                        }
                        let inode = self.inode(orphan)?;
                        self.disk.check_inode(orphan, &inode)?;
                        if is_asked(orphan) && !self.settle_orphan(orphan, inode, said)? {
                            return Ok(false);
                        }
                    }
                    self.empty_list(n, &list, at);
                }
            }
        }
        if self.orphan_file().is_some() {
            let features = self.disk.restrict() & !ORPHANS;
            put32(&mut self.disk.sb, 100, features);
        }
        Ok(true)
    }
    /// Remove a file without names, or what lies past the end of one with a name.
    fn settle_orphan(
        &mut self,
        n: usize,
        mut inode: Vec<u8>,
        said: &mut Vec<String>,
    ) -> Result<bool> {
        let kind = mode(&inode) >> 12;
        if !matches!(kind, 1 | 2 | 4 | 6 | 8 | 10 | 12) {
            return Ok(false);
        }
        let named = word(&inode, 26) != 0;
        // A checksum that fits shows that the count of links is what the system
        // wrote. Without one, the full check settles what a directory names.
        if !named && !self.disk.has_sums() && self.is_live(n, &inode)? {
            return Ok(false);
        }
        let id = |low, high| word(&inode, low) | word(&inode, high) << 16;
        said.push(format!(
            "{} orphaned inode {n} (uid={}, gid={}, mode=0{:o}, size={})",
            if named { "Truncating" } else { "Clearing" },
            id(2, 0x78),
            id(24, 0x7a),
            mode(&inode),
            length(&inode)
        ));
        let size = self.disk.size;
        // A directory and a symbolic link are never cut short.
        let keep = match named {
            false => 0,
            true if kind != 8 || is_inline(&inode) => return Ok(self.unchain(n, inode).is_ok()),
            true => length(&inode).div_ceil(size),
        };
        let runs = self.disk.map(self.f, n, &inode)?;
        // Blocks past the end stay with a cluster that has others before it.
        let ratio = self.disk.ratio;
        let half = keep / ratio * ratio..keep;
        let shared = runs.iter().any(|run| match run.place {
            Use::Data(first) => first < half.end && first + run.count > half.start,
            _ => false,
        });
        let stays = if shared {
            keep.next_multiple_of(ratio)
        } else {
            keep
        };
        let mut free = Vec::new();
        for run in &runs {
            let gone = match run.place {
                Use::Data(first) => stays.saturating_sub(first).min(run.count)..run.count,
                Use::Pointers(_) | Use::Node(_) if named => 0..0,
                Use::Pointers(_) | Use::Node(_) => 0..run.count,
            };
            free.extend(run.block + gone.start..run.block + gone.end);
        }
        if named {
            // Blocks that only led to what is gone go with it.
            self.shorten(n, &mut inode, keep, &mut free)?;
            let rest = length(&inode) % size;
            if rest != 0 {
                let last = runs.iter().find_map(|run| match run.place {
                    Use::Data(first)
                        if (first..first + run.count).contains(&(keep - 1)) && !run.unwritten =>
                    {
                        Some(run.block + keep - 1 - first)
                    }
                    _ => None,
                });
                if let Some(last) = last {
                    let mut block = self.block(last)?;
                    block[rest..].fill(0);
                    self.stage(last, block);
                }
            }
        } else {
            free.extend(self.count_values(&inode, false)?);
            let at = attribute_block(&inode);
            if at != 0 {
                let mut block = self.block(at)?;
                let count = long(&block, 4);
                if long(&block, 0) != ATTRIBUTES || count == 0 {
                    return Ok(false);
                }
                if count == 1 {
                    free.push(at);
                } else {
                    put32(&mut block, 4, count - 1);
                    self.stage_attributes(at, block);
                }
            }
        }
        if !self.free_blocks(&mut free)? {
            return Ok(false);
        }
        if named {
            free.dedup_by_key(|at| *at / ratio);
            let blocks = self.disk.held(&inode).saturating_sub(free.len() * ratio);
            self.hold(&mut inode, blocks);
            return self.unchain(n, inode).map(|_| true);
        }
        put32(&mut inode, 20, self.time);
        self.stage_inode(n, inode.clone())?;
        self.free_inode(n, is_directory(&inode))
    }
    /// Take an inode out of the chain of orphans.
    fn unchain(&mut self, n: usize, mut inode: Vec<u8>) -> Result<()> {
        put32(&mut inode, 20, 0);
        self.stage_inode(n, inode)
    }
    pub fn hold(&self, inode: &mut [u8], blocks: usize) {
        let unit = if self.disk.whole_blocks(inode) {
            1
        } else {
            self.disk.size / 512
        };
        put32(inode, 28, blocks * unit & 0xffff_ffff);
        if self.disk.restrict() & HUGE_FILE != 0 {
            put(inode, 0x74, blocks * unit >> 32);
        }
    }
    /// Take what lies from a block of a file on out of its map, and list the
    /// blocks of the map that hold nothing any more.
    fn shorten(
        &mut self,
        n: usize,
        inode: &mut Vec<u8>,
        keep: usize,
        free: &mut Vec<usize>,
    ) -> Result<()> {
        if has_extents(inode) {
            let seed = self.seed(n, inode);
            let mut root = inode[40..100].to_vec();
            self.shorten_node(&mut root, seed, keep, free)?;
            if word(&root, 2) == 0 {
                put(&mut root, 6, 0);
            }
            inode[40..100].copy_from_slice(&root);
            return Ok(());
        }
        let per = self.disk.size / 4;
        let mut first = 0;
        for i in 0usize..15 {
            let depth = i.saturating_sub(11);
            let block = long(inode, 40 + i * 4);
            if self.shorten_pointers(block, depth, first, keep, free)? {
                put32(inode, 40 + i * 4, 0);
            }
            first += per.pow(depth as u32);
        }
        Ok(())
    }
    /// The answer says whether the pointer leads to nothing that is kept.
    fn shorten_pointers(
        &mut self,
        at: usize,
        depth: usize,
        first: usize,
        keep: usize,
        free: &mut Vec<usize>,
    ) -> Result<bool> {
        let per = self.disk.size / 4;
        if at == 0 || first + per.pow(depth as u32) <= keep {
            return Ok(false);
        }
        if depth > 0 {
            let mut block = self.block(at)?;
            let span = per.pow(depth as u32 - 1);
            let mut changed = false;
            for i in 0..per {
                let next = long(&block, i * 4);
                if self.shorten_pointers(next, depth - 1, first + i * span, keep, free)? {
                    put32(&mut block, i * 4, 0);
                    changed = true;
                }
            }
            if first < keep {
                if changed {
                    self.stage(at, block);
                }
                return Ok(false);
            }
            free.push(at);
        }
        Ok(first >= keep)
    }
    fn shorten_node(
        &mut self,
        node: &mut [u8],
        seed: u32,
        keep: usize,
        free: &mut Vec<usize>,
    ) -> Result<()> {
        let (count, depth) = (word(node, 2), word(node, 6));
        let mut left = 0;
        for i in 0..count {
            let at = 12 + 12 * i;
            let first = long(node, at);
            if depth > 0 {
                let block = long(node, at + 4) | word(node, at + 8) << 32;
                let mut child = self.block(block)?;
                self.shorten_node(&mut child, seed, keep, free)?;
                if word(&child, 2) == 0 {
                    free.push(block);
                    continue;
                }
                self.stage_node(block, child, seed);
            } else {
                if first >= keep {
                    continue;
                }
                let length = word(node, at + 4);
                let (count, unwritten) = if length > 0x8000 {
                    (length - 0x8000, 0x8000)
                } else {
                    (length, 0)
                };
                put(node, at + 4, count.min(keep - first) + unwritten);
            }
            left += 1;
        }
        // What is kept comes first.
        put(node, 2, left);
        Ok(())
    }
    /// Give a node of a tree of extents its checksum, and stage it if it changed.
    pub fn stage_node(&mut self, at: usize, mut node: Vec<u8>, seed: u32) {
        if self.disk.has_sums() {
            let end = 12 + 12 * word(&node, 4);
            let sum = crc32c(seed, &node[..end]) as usize;
            put32(&mut node, end, sum);
        }
        self.stage(at, node);
    }
}
