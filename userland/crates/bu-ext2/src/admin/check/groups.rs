//! The bitmaps and the counts of the block groups, which the last pass of a
//! check compares with what the others found.
use super::super::files::{attribute_block, is_directory, Use, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::edit::refuse;
use super::maps::{fill, seek, Blocks, KIND, USED};
use super::orphans::List;
use super::volume::Volume;
use super::Problem;
use crate::crc::crc32c;
use std::ops::Range;

/// Name what two bitmaps disagree on: a plus for what `live` alone holds, a
/// minus for what `stored` alone holds, and runs in parentheses. A bit stands for so
/// many blocks.
fn differences(
    list: &mut String,
    (base, ratio): (usize, usize),
    n: usize,
    stored: &[u8],
    live: &[u8],
) {
    let mut i = 0;
    while i < n {
        if i % 8 == 0 && stored[i / 8] == live[i / 8] {
            i += 8;
            continue;
        }
        let sign = |i: usize| match (i < n && bit(live, i), i < n && bit(stored, i)) {
            (true, false) => Some('+'),
            (false, true) => Some('-'),
            _ => None,
        };
        let Some(c) = sign(i) else {
            i += 1;
            continue;
        };
        let start = i;
        while sign(i + 1) == Some(c) {
            i += 1;
        }
        *list += &if start == i {
            format!(" {c}{}", base + i * ratio)
        } else {
            format!(" {c}({}--{})", base + start * ratio, base + i * ratio)
        };
        i += 1;
    }
}
pub(super) fn ones(map: &[u8], n: usize) -> usize {
    let whole: usize = map[..n / 8].iter().map(|b| b.count_ones() as usize).sum();
    whole + (n / 8 * 8..n).filter(|&i| bit(map, i)).count()
}
/// How many of the bits are clear after the last one that is set.
fn tail(map: &[u8], n: usize) -> usize {
    n - (0..n).rev().find(|&i| bit(map, i)).map_or(0, |i| i + 1)
}
/// The bits past the last one that stands for something are set.
fn padded(map: &[u8], n: usize) -> bool {
    seek(map, n, map.len() * 8, false) == map.len() * 8
}
/// The kinds of bitmaps that a group has.
#[derive(Clone, Copy, PartialEq)]
enum Of {
    Blocks,
    Inodes,
}
/// A bitmap of a group, as it is stored.
struct Stored {
    map: Vec<u8>,
    /// Its group says that it was never written.
    absent: bool,
    sound: bool,
}

impl Volume<'_> {
    /// Drop what was staged, before anything was agreed on.
    fn stored(&mut self, g: usize, of: Of) -> Result<Stored> {
        let group = self.group(g);
        let (flag, at, bytes, sum) = match of {
            Of::Blocks => (
                BLOCKS_UNUSED,
                group.block_map,
                self.disk.per / self.disk.ratio / 8,
                group.block_map_sum,
            ),
            Of::Inodes => (
                INODES_UNUSED,
                group.inode_map,
                self.disk.ipg / 8,
                group.inode_map_sum,
            ),
        };
        if group.says(flag) {
            let map = match of {
                Of::Blocks => self.disk.block_map(self.f, g, &group)?,
                Of::Inodes => vec![0; self.disk.size],
            };
            return Ok(Stored {
                map,
                absent: true,
                sound: true,
            });
        }
        let map = self.block(at)?;
        let mask = if self.disk.desc >= 64 {
            u32::MAX
        } else {
            0xffff
        };
        let sound =
            !self.disk.has_sums() || (crc32c(self.disk.seed, &map[..bytes]) & mask) as usize == sum;
        Ok(Stored {
            map,
            absent: false,
            sound,
        })
    }
    /// Stage a bitmap with its padding and its checksum. The group has one from
    /// then on.
    fn store(&mut self, g: usize, of: Of, mut map: Vec<u8>) {
        let group = self.group(g);
        let (at, n, bytes) = match of {
            Of::Blocks => (
                group.block_map,
                self.clusters(g),
                self.disk.per / self.disk.ratio / 8,
            ),
            Of::Inodes => (group.inode_map, self.disk.ipg, self.disk.ipg / 8),
        };
        let end = map.len() * 8;
        fill(&mut map, n..end);
        let sum = if self.disk.has_sums() {
            crc32c(self.disk.seed, &map[..bytes]) as usize
        } else {
            0
        };
        // The inodes at the end of the table that were never used go down when one
        // of them is taken.
        let left = tail(&map, self.disk.ipg);
        let sums = group.expected.is_some();
        self.describe(g, |d| match of {
            Of::Blocks => {
                d.clear(BLOCKS_UNUSED);
                d.block_map_sum(sum);
            }
            Of::Inodes => {
                d.clear(INODES_UNUSED);
                d.inode_map_sum(sum);
                if sums && group.unused > left {
                    d.unused(left);
                }
            }
        });
        self.stage(at, map);
    }
    /// How many clusters a group has, which are single blocks on most volumes.
    pub fn clusters(&self, g: usize) -> usize {
        self.disk.span(g).len().div_ceil(self.disk.ratio)
    }
    /// The clusters of a group that have some of its blocks.
    fn in_group(&self, g: usize, blocks: &Range<usize>) -> Range<usize> {
        let start = self.disk.span(g).start;
        (blocks.start - start) / self.disk.ratio..(blocks.end - start).div_ceil(self.disk.ratio)
    }
    /// Take blocks out of the bitmaps, unless one of them is free or holds what
    /// the volume itself needs.
    pub fn free_blocks(&mut self, blocks: &mut [usize]) -> Result<bool> {
        blocks.sort_unstable();
        if blocks.windows(2).any(|w| w[0] == w[1]) {
            return Ok(false);
        }
        let ratio = self.disk.ratio;
        let mut rest = &*blocks;
        let mut all = 0;
        while let Some(&first) = rest.first() {
            if first < self.disk.first || first >= self.disk.blocks {
                return Ok(false);
            }
            let g = (first - self.disk.first) / self.disk.per;
            let span = self.disk.span(g);
            let (here, after) = rest.split_at(rest.partition_point(|&b| b < span.end));
            rest = after;
            let own = self.own(g);
            if own.iter().any(|range| {
                let next = here.partition_point(|&b| b < range.start / ratio * ratio);
                here.get(next)
                    .is_some_and(|&b| b < range.end.next_multiple_of(ratio))
            }) {
                return Ok(false);
            }
            let mut stored = self.stored(g, Of::Blocks)?;
            if !stored.sound {
                return Ok(false);
            }
            let mut clusters: Vec<_> = here.iter().map(|b| (b - span.start) / ratio).collect();
            clusters.dedup();
            for &i in &clusters {
                if !bit(&stored.map, i) {
                    return Ok(false);
                }
                stored.map[i / 8] &= !(1 << (i % 8));
            }
            all += clusters.len() * ratio;
            let free = self.group(g).free_blocks.saturating_add(clusters.len());
            self.store(g, Of::Blocks, stored.map);
            self.describe(g, |d| d.free_blocks(free));
        }
        let free = self.disk.wide(12, 0x158).saturating_add(all);
        self.free_in_all(free);
        Ok(true)
    }
    /// What the volume keeps of its own in a group. The bitmaps and the inodes of
    /// several groups can lie together.
    pub fn own(&self, g: usize) -> Vec<Range<usize>> {
        let copies = self.disk.copies(g);
        let mut own: Vec<_> = copies.superblock.iter().map(|&at| at..at + 1).collect();
        if let Some((first, count)) = copies.descriptors {
            own.push(first..first + count + copies.reserved);
        }
        own.extend(self.disk.protected().map(|at| at..at + 1));
        let groups = if self.disk.incompat() & FLEX != 0 {
            let each = 1 << self.disk.sb[0x174].min(31);
            let first = g - g % each;
            first..(first + 2 * each).min(self.count())
        } else {
            g..g + 1
        };
        for g in groups {
            let group = self.group(g);
            for (first, count) in [
                (group.block_map, 1),
                (group.inode_map, 1),
                (group.table, self.disk.table),
            ] {
                own.push(first..first.saturating_add(count));
            }
        }
        own
    }
    /// Have the bitmaps say that blocks of one group are in use now, or free, and
    /// the counts as well once they are right.
    pub fn enter(&mut self, blocks: Range<usize>, used: bool) -> Result<()> {
        if self.free.is_some() {
            // The bitmaps are written once, when all is known.
            return Ok(());
        }
        let g = (blocks.start - self.disk.first) / self.disk.per;
        let clusters = self.in_group(g, &blocks);
        let mut stored = self.stored(g, Of::Blocks)?;
        for i in clusters.clone() {
            if used {
                mark(&mut stored.map, i);
            } else {
                stored.map[i / 8] &= !(1 << (i % 8));
            }
        }
        self.store(g, Of::Blocks, stored.map);
        if self.counted {
            let after = |free: usize, count: usize| {
                if used {
                    free.saturating_sub(count)
                } else {
                    free.saturating_add(count)
                }
            };
            let free = after(self.group(g).free_blocks, clusters.len());
            self.describe(g, |d| d.free_blocks(free));
            let all = clusters.len() * self.disk.ratio;
            self.free_in_all(after(self.disk.wide(12, 0x158), all));
        }
        Ok(())
    }
    /// Have the bitmap and the counts say what is known of one block. One that a
    /// file has counts again when it is used, as the file gets another for it.
    pub fn adjust(&mut self, block: usize, used: bool) -> Result<()> {
        let g = (block - self.disk.first) / self.disk.per;
        let i = (block - self.disk.first) % self.disk.per / self.disk.ratio;
        if !used && !bit(&self.stored(g, Of::Blocks)?.map, i) {
            return Ok(());
        }
        let counted = std::mem::replace(&mut self.counted, true);
        let entered = self.enter(block..block + 1, used);
        self.counted = counted;
        entered
    }
    /// Have the bitmaps say that all blocks that were taken are in use.
    pub fn enter_taken(&mut self) -> Result<()> {
        for g in 0..self.count() {
            let taken = self.taken.map(g, self.disk.size);
            if taken.iter().any(|&b| b != 0) {
                let mut stored = self.stored(g, Of::Blocks)?;
                stored
                    .map
                    .iter_mut()
                    .zip(taken)
                    .for_each(|(b, more)| *b |= more);
                self.store(g, Of::Blocks, stored.map);
            }
        }
        Ok(())
    }
    pub fn free_in_all(&mut self, free: usize) {
        put32(&mut self.disk.sb, 12, free & 0xffff_ffff);
        if self.disk.incompat() & WIDE != 0 {
            put32(&mut self.disk.sb, 0x158, free >> 32);
        }
    }
    pub fn take_inode(&mut self, n: usize, directory: bool) -> Result<()> {
        let (g, i) = ((n - 1) / self.disk.ipg, (n - 1) % self.disk.ipg);
        let mut stored = self.stored(g, Of::Inodes)?;
        mark(&mut stored.map, i);
        self.store(g, Of::Inodes, stored.map);
        let group = self.group(g);
        self.describe(g, |d| {
            d.free_inodes(group.free_inodes.saturating_sub(1));
            if directory {
                d.directories((group.directories + 1).min(65535));
            }
        });
        let free = long(&self.disk.sb, 16).saturating_sub(1);
        put32(&mut self.disk.sb, 16, free);
        Ok(())
    }
    /// Take an inode that a repair removed out of the bitmap and the counts,
    /// unless the bitmap is damaged.
    pub fn free_inode(&mut self, n: usize, directory: bool) -> Result<bool> {
        let (g, i) = ((n - 1) / self.disk.ipg, (n - 1) % self.disk.ipg);
        let mut stored = self.stored(g, Of::Inodes)?;
        if !stored.sound || !bit(&stored.map, i) {
            return Ok(false);
        }
        stored.map[i / 8] &= !(1 << (i % 8));
        self.store(g, Of::Inodes, stored.map);
        let group = self.group(g);
        self.describe(g, |d| {
            d.free_inodes(group.free_inodes.saturating_add(1));
            if directory {
                d.directories(group.directories.saturating_sub(1));
            }
        });
        let free = long(&self.disk.sb, 16) + 1;
        put32(&mut self.disk.sb, 16, free);
        Ok(true)
    }

    /// Have the bitmap alone say that an inode is in use, or free.
    pub fn flip_inode(&mut self, n: usize, used: bool) -> Result<()> {
        let (g, i) = ((n - 1) / self.disk.ipg, (n - 1) % self.disk.ipg);
        let mut stored = self.stored(g, Of::Inodes)?;
        if used {
            mark(&mut stored.map, i);
        } else {
            stored.map[i / 8] &= !(1 << (i % 8));
        }
        self.store(g, Of::Inodes, stored.map);
        Ok(())
    }
    /// Learn from the bitmaps which blocks are in use.
    pub fn learn_blocks(&mut self) -> Result<()> {
        self.blocks = Blocks::none(&self.disk);
        for g in 0..self.disk.count {
            let group = self.group(g);
            let map = self.disk.block_map(self.f, g, &group)?;
            let span = self.disk.span(g);
            let (count, ratio) = (self.clusters(g), self.disk.ratio);
            let mut at = seek(&map, 0, count, true);
            while at < count {
                let end = seek(&map, at, count, false);
                let blocks = (end * ratio).min(span.len()) - at * ratio;
                self.blocks.claim(span.start + at * ratio, blocks, |_| {});
                at = seek(&map, end, count, true);
            }
            for own in self.own(g) {
                self.blocks.claim(own.start, own.len(), |_| {});
            }
        }
        Ok(())
    }
    /// Whether the bitmap says that an inode is in use.
    pub fn is_in_use(&mut self, n: usize) -> Result<bool> {
        let (g, i) = ((n - 1) / self.disk.ipg, (n - 1) % self.disk.ipg);
        let group = self.group(g);
        Ok(bit(&self.disk.inode_map(self.f, g, &group)?, i))
    }
    /// Have the bitmap and the counts say that an inode is in use. Those before it
    /// that were never used may hold what was on the disk before.
    pub fn use_inode(&mut self, n: usize, directory: bool) -> Result<()> {
        let (g, i) = ((n - 1) / self.disk.ipg, (n - 1) % self.disk.ipg);
        let group = self.group(g);
        if group.expected.is_some() {
            let known = if group.says(INODES_UNUSED) {
                0
            } else {
                self.disk.ipg.saturating_sub(group.unused)
            };
            for k in known..i {
                let (block, at) = self.inode_place(g * self.disk.ipg + k + 1);
                let mut data = self.block(block)?;
                data[at..at + self.disk.inode_bytes()].fill(0);
                self.stage(block, data);
            }
        }
        self.take_inode(n, directory)
    }
    /// Have an inode and its blocks be free. What it says of them stays. When it is `known`
    /// which blocks are in use, these are not any more.
    pub fn release_file(&mut self, n: usize, known: bool) -> Result<()> {
        let mut inode = self.inode(n)?;
        let mut blocks = Vec::new();
        for run in self.disk.map(self.f, n, &inode)? {
            blocks.extend(run.block..run.block + run.count);
        }
        blocks.extend(self.count_values(&inode, false)?);
        let at = attribute_block(&inode);
        if at != 0 {
            let mut block = self.block(at)?;
            if long(&block, 0) != ATTRIBUTES {
                return refuse(format!("the block {at} with the attributes is damaged"));
            }
            match long(&block, 4) {
                0 | 1 => blocks.push(at),
                users => {
                    put32(&mut block, 4, users - 1);
                    self.stage_attributes(at, block);
                }
            }
        }
        if !self.free_blocks(&mut blocks)? || !self.free_inode(n, is_directory(&inode))? {
            return refuse(format!(
                "the bitmaps do not fit inode {n}: run e2fsck first"
            ));
        }
        for at in blocks {
            self.spared.claim(at, 1, |_| {});
            if known {
                self.blocks.release(at);
            }
        }
        put32(&mut inode, 20, self.time);
        self.stage_inode(n, inode)
    }
    /// What the bitmaps of all groups should hold, and which of them are not as
    /// they should be.
    fn compare(&mut self, of: Of) -> Result<()> {
        let mut list = String::new();
        let mut wrong = Vec::new();
        let name = match of {
            Of::Blocks => "Block",
            Of::Inodes => "Inode",
        };
        let done = if of == Of::Blocks { 0 } else { self.count() };
        for g in 0..self.count() {
            self.step(done + g, 2 * self.count())?;
            let stored = self.stored(g, of)?;
            let (base, n) = match of {
                Of::Blocks => ((self.disk.span(g).start, self.disk.ratio), self.clusters(g)),
                Of::Inodes => ((g * self.disk.ipg + 1, 1), self.disk.ipg),
            };
            let live = self.live(g, of);
            let before = list.len();
            differences(&mut list, base, n, &stored.map, &live);
            if list.len() > before {
                wrong.push(g);
            }
        }
        if wrong.is_empty() {
            return Ok(());
        }
        let text = format!("{name} bitmap differences: {list}");
        if self.ask(Problem::new(text).line().silent())? {
            for g in wrong {
                let live = self.live(g, of);
                self.store(g, of, live);
            }
        }
        Ok(())
    }
    fn live(&self, g: usize, of: Of) -> Vec<u8> {
        match of {
            Of::Blocks => self.blocks.map(g, self.disk.size),
            Of::Inodes => {
                let mut map = self.nodes.map(g, self.disk.size);
                // The inodes before the first that files can have are never free.
                let kept = (self.first_inode() - 1).saturating_sub(g * self.disk.ipg);
                fill(&mut map, 0..kept.min(self.disk.ipg));
                map
            }
        }
    }
    /// Compare a count of a group or of the volume with what was counted.
    fn total(&mut self, text: String, volume: bool) -> Result<bool> {
        let problem = Problem::new(text).line().silent();
        self.ask(if volume { problem.small() } else { problem })
    }
    pub fn groups(&mut self) -> Result<()> {
        self.pass(5)?;
        // The totals below are of what the bitmaps say once each was repaired or
        // left as it is.
        self.compare(Of::Blocks)?;
        let mut free = 0;
        for g in 0..self.count() {
            let n = self.clusters(g);
            let left = n - ones(&self.stored(g, Of::Blocks)?.map, n);
            let said = self.group(g).free_blocks;
            if left != said {
                let text =
                    format!("Free blocks count wrong for group #{g} ({said}, counted={left}).");
                if self.total(text, false)? {
                    self.describe(g, |d| d.free_blocks(left));
                }
            }
            free += left * self.disk.ratio;
        }
        let said = self.disk.wide(12, 0x158);
        if said != free {
            let text = format!("Free blocks count wrong ({said}, counted={free}).");
            if self.total(text, true)? {
                self.free_in_all(free);
            }
        }
        self.compare(Of::Inodes)?;
        let mut free = 0;
        let ipg = self.disk.ipg;
        for g in 0..self.count() {
            let stored = self.stored(g, Of::Inodes)?;
            let left = ipg - ones(&stored.map, ipg);
            let group = self.group(g);
            if left != group.free_inodes {
                let text = format!(
                    "Free inodes count wrong for group #{g} ({}, counted={left}).",
                    group.free_inodes
                );
                if self.total(text, false)? {
                    self.describe(g, |d| d.free_inodes(left));
                }
            }
            let directories = (0..self.nodes.known(g))
                .filter(|&i| bit(&stored.map, i))
                .filter(|&i| self.nodes.state(g * ipg + i + 1) & (USED | KIND) == USED | 2)
                .count();
            if directories != group.directories {
                let text = format!(
                    "Directories count wrong for group #{g} ({}, counted={directories}).",
                    group.directories
                );
                if self.total(text, false)? {
                    self.describe(g, |d| d.directories(directories));
                }
            }
            free += left;
            // The kernel does not look at inodes that were never used, and each
            // file that goes can leave more of them.
            let never = tail(&stored.map, ipg);
            let kept = stored.absent || self.looks() || self.tally.errors;
            if group.expected.is_some() && !kept && group.unused < never {
                self.describe(g, |d| d.unused(never));
            }
        }
        let said = long(&self.disk.sb, 16);
        if said != free {
            let text = format!("Free inodes count wrong ({said}, counted={free}).");
            if self.total(text, true)? {
                put32(&mut self.disk.sb, 16, free);
            }
        }
        let kinds = [(Of::Inodes, "inode"), (Of::Blocks, "block")];
        for (of, name) in kinds {
            self.padding(of, name)?;
        }
        for (of, name) in kinds {
            self.unsound(of, name)?;
        }
        self.orphan_file_is_clean()?;
        self.step(2 * self.count(), 2 * self.count())
    }
    /// Give the bitmaps that are right their checksums.
    fn unsound(&mut self, of: Of, name: &str) -> Result<()> {
        let mut first = format!(
            "{}{} bitmap differences: ",
            name[..1].to_uppercase(),
            &name[1..]
        );
        for g in 0..self.count() {
            if self.stored(g, of)?.sound {
                continue;
            }
            let text = format!("Group {g} {name} bitmap does not match checksum.");
            let problem = Problem::new(text)
                .line()
                .latched(std::mem::take(&mut first));
            if self.ask(problem)? {
                // The others get theirs as well.
                return self.store_all(g, of);
            }
        }
        Ok(())
    }
    /// Give the bitmaps of the groups from one on their padding and checksums.
    fn store_all(&mut self, from: usize, of: Of) -> Result<()> {
        for g in from..self.count() {
            let stored = self.stored(g, of)?;
            if !stored.absent {
                self.store(g, of, stored.map);
            }
        }
        Ok(())
    }
    fn padding(&mut self, of: Of, name: &str) -> Result<()> {
        for g in 0..self.count() {
            let n = match of {
                Of::Blocks => self.disk.span(g).len(),
                Of::Inodes => self.disk.ipg,
            };
            let stored = self.stored(g, of)?;
            if stored.absent || padded(&stored.map, n) {
                continue;
            }
            let text = format!("Padding at end of {name} bitmap is not set.");
            if self.ask(Problem::new(text).after(" "))? {
                self.store_all(g, of)?;
            }
            break;
        }
        Ok(())
    }
    /// After a check the file that lists orphans is empty.
    fn orphan_file_is_clean(&mut self) -> Result<()> {
        let Some(n) = self.orphan_file() else {
            let features = self.disk.restrict() & !ORPHANS;
            if features != self.disk.restrict() {
                let text = "Feature orphan_present is set but feature orphan_file is not.";
                if self.ask(Problem::new(text).line().clear())? {
                    put32(&mut self.disk.sb, 100, features);
                }
            }
            return Ok(());
        };
        let inode = self.inode(n)?;
        if word(&inode, 26) == 0 {
            // The kernel does not mount a volume without the file that it names.
            let text = format!("Orphan file (inode {n}) is not in use.");
            if self.ask(Problem::new(text).line().clear())? {
                self.no_orphan_file();
            }
            return Ok(());
        }
        self.whole_orphan_file(n)?;
        if self.orphan_file().is_none() {
            return Ok(());
        }
        let (inode, mut clean) = (self.inode(n)?, true);
        for run in self.disk.map(self.f, n, &inode)? {
            let Use::Data(first) = run.place else {
                continue;
            };
            for i in 0..run.count {
                let at = run.block + i;
                if matches!(self.orphan_list(n, &inode, at)?, List::Sound(list) if list.is_empty())
                {
                    continue;
                }
                let text = format!("Orphan file (inode {n}) block {} is not clean.", first + i);
                if self.ask(Problem::new(text).line().clear())? {
                    self.empty_list(n, &inode, at);
                } else {
                    clean = false;
                }
            }
        }
        if !clean {
            let text = "Failed to initialize orphan file.";
            self.ask(Problem::new(text).line().recreate())?;
        } else if !self.looks() {
            let features = self.disk.restrict() & !ORPHANS;
            put32(&mut self.disk.sb, 100, features);
        } else if self.disk.restrict() & ORPHANS != 0 {
            // A mounted volume has it, and one that was not unmounted.
            let text = "Feature orphan_present is set but orphan file is clean.";
            self.ask(Problem::new(text).line().clear().small())?;
        }
        Ok(())
    }
}

#[test]
fn differences_are_in_runs() {
    let mut list = String::new();
    differences(
        &mut list,
        (100, 1),
        24,
        &[0b1110_0001, 0, 255],
        &[0, 0b1010, 255],
    );
    assert_eq!(list, " -100 -(105--107) +109 +111");
    list.clear();
    differences(&mut list, (64, 4), 8, &[0b110_0000], &[0b10]);
    assert_eq!(list, " +68 -(84--88)");
    assert_eq!((ones(&[255, 255], 11), padded(&[7, 255], 3)), (11, false));
    assert!(padded(&[0xf8, 255], 3));
}
