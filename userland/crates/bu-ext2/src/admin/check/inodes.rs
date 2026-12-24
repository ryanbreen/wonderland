//! The first pass: each inode by itself, the blocks that it uses, and its
//! attributes. From the kernel.org ext4 documentation.
use super::super::files::{attribute_block, has_extents, length, mode, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::maps::{HOLLOW, KIND, ODD, USED};
use super::volume::{Folder, Page, Shared, Volume};
use super::{Halt, Problem};
use crate::crc::{crc32c, inode_sum};

const INDEX: usize = 0x1000;
const EXTENT_MAP: usize = 0x8_0000;
/// The flags of features that this check does not know: encryption, data in the
/// inode, checksums of a file, and names without case.
const FOREIGN: usize = ENCRYPTED | INLINE | CASELESS | 0x10_0000;
const ENCRYPTED: usize = 0x800;
const HOLDS_VALUE: usize = 0x20_0000;
const INLINE: usize = 0x1000_0000;
const CASELESS: usize = 0x4000_0000;

/// The type of an inode, as directory entries give it.
pub fn kind(inode: &[u8]) -> u8 {
    match mode(inode) >> 12 {
        8 => 1,
        4 => 2,
        2 => 3,
        6 => 4,
        1 => 5,
        12 => 6,
        10 => 7,
        _ => 0,
    }
}
/// What the way through the blocks of one inode has found.
#[derive(Default)]
struct Walk {
    /// All blocks, with those that lead to others.
    count: usize,
    /// The place after the last block of the file.
    end: usize,
    /// The same, without room at the end that was never written.
    written: usize,
    /// The block that would go on from the last one.
    next: Option<usize>,
    scattered: bool,
    /// Something was damaged, so that the counts mean nothing.
    broken: bool,
}
impl Walk {
    fn run(&mut self, block: usize, count: usize) {
        self.scattered |= self.next.is_some_and(|next| next != block);
        self.next = Some(block + count);
        self.count += count;
    }
}
/// What is wrong with a list of attributes.
enum Flaw {
    Size(usize),
    Room,
}
/// Check the entries that begin at `at`, whose values are counted from `base`.
fn flaw(data: &[u8], mut at: usize, base: usize) -> Option<Flaw> {
    let mut values = Vec::new();
    loop {
        let Some(head) = data.get(at..at + 4) else {
            return Some(Flaw::Room);
        };
        if long(head, 0) == 0 {
            break;
        }
        let Some(entry) = data.get(at..at + 16) else {
            return Some(Flaw::Room);
        };
        let next = at + (16 + usize::from(entry[0])).next_multiple_of(4);
        if next + 4 > data.len() || long(entry, 4) != 0 {
            return Some(Flaw::Room);
        }
        let (start, size) = (base + word(entry, 2), long(entry, 8));
        if size > 0 {
            if size > data.len() || start + size > data.len() {
                return Some(Flaw::Size(size));
            }
            // The kernel fills each value up to four bytes.
            values.push((start, start + size.next_multiple_of(4)));
        }
        at = next;
    }
    values.sort_unstable();
    let mut free = at + 4;
    for (start, end) in values {
        if start < free || end > data.len() {
            return Some(Flaw::Room);
        }
        free = end;
    }
    None
}

impl Volume<'_> {
    /// Go through all inodes that were ever used.
    pub fn inodes_pass(&mut self) -> Result<()> {
        self.own_blocks()?;
        let resize = self.resize_inode()?;
        if self.tally.hidden && !self.looks() {
            return Ok(());
        }
        self.pass(1)?;
        if !self.looks() && !self.orphan_file_fits()? {
            let n = self.orphan_file().unwrap_or(0);
            let text = format!("Orphan file (inode {n}) does not list orphans.");
            return self.hide(Problem::new(text).line().recreate());
        }
        let bytes = self.disk.inode_bytes();
        let mut orphans = None;
        for g in 0..self.count() {
            let group = self.group(g);
            if group.says(INODES_UNUSED) {
                continue;
            }
            let kept = self.disk.ipg.saturating_sub(group.unused);
            let used = if group.expected == Some(group.sum) {
                kept
            } else {
                self.disk.ipg
            };
            // Inodes in use that a descriptor with a wrong checksum hides.
            let hidden = match group.expected {
                Some(_) if group.flags & INODES_UNUSED != 0 => 0,
                Some(_) => kept,
                None => used,
            };
            let blocks = (used * bytes).div_ceil(self.disk.size);
            let table = self.run(group.table, blocks)?;
            // The original looks at files with blocks of pointers or attributes
            // after the others of their group, in the order of those blocks.
            let mut later = Vec::new();
            for (i, inode) in table.chunks_exact(bytes).take(used).enumerate() {
                let n = g * self.disk.ipg + i + 1;
                if inode.iter().all(|&b| b == 0) && n != 2 {
                    continue;
                }
                let mut inode = inode.to_vec();
                if !self.fields(n, &mut inode, &mut orphans)? {
                    continue;
                }
                self.tally.errors |= i >= hidden;
                let pointers = (12..15).map(|i| long(&inode, 40 + i * 4)).find(|&b| b != 0);
                let key = pointers.unwrap_or(attribute_block(&inode));
                if n != 7 && key != 0 && !has_extents(&inode) && matches!(kind(&inode), 1 | 2 | 7) {
                    later.push((key, n, inode));
                } else {
                    self.content(n, inode, resize)?;
                }
            }
            later.sort_unstable_by_key(|&(key, n, _)| (key, n));
            for (_, n, inode) in later {
                self.content(n, inode, resize)?;
            }
        }
        self.folders.sort_unstable_by_key(|folder| folder.node);
        self.shared_attributes()?;
        self.claimed_twice()
    }
    /// The blocks that the volume needs for itself.
    fn own_blocks(&mut self) -> Result<()> {
        for g in 0..self.count() {
            let group = self.group(g);
            let table = self.disk.table;
            for (what, at, count, room) in [
                ("Block bitmap", group.block_map, 1, true),
                ("Inode bitmap", group.inode_map, 1, true),
                ("Inode table", group.table, table, false),
            ] {
                if !self.disk.places(g, at, count) {
                    let mut text = format!("{what} for group {g} is not in group.  (block {at})");
                    if !room {
                        text += "\nWARNING: SEVERE DATA LOSS POSSIBLE.";
                    }
                    self.hide(Problem::new(text).line().relocate())?;
                    return Err(Error::other(Halt::Stopped));
                }
            }
            let copies = self.disk.copies(g);
            let (first, count) = copies.descriptors.unwrap_or_default();
            let span = self.disk.span(g);
            let mut twice = None;
            for (at, count) in [
                (
                    copies.superblock.unwrap_or(span.start),
                    copies.superblock.iter().len(),
                ),
                (first.max(span.start), count),
                (group.block_map, 1),
                (group.inode_map, 1),
                (group.table, table),
            ] {
                if at + count > self.disk.blocks {
                    return Err(CORRUPT.into());
                }
                self.blocks.claim(at, count, |run| {
                    twice.get_or_insert(run.start);
                });
            }
            if let Some(b) = twice {
                let text = format!(
                    "Group {g}'s bitmaps or inodes lie at block {b}, which the filesystem needs for something else."
                );
                self.hide(Problem::new(text).line().relocate())?;
            }
        }
        Ok(())
    }
    /// Whether the inode that holds the room for the group table to grow is as it
    /// should be: one block of pointers to the first of them, which in turn point
    /// to their copies.
    fn resize_inode(&mut self) -> Result<bool> {
        if self.inodes() < 7 {
            return Ok(true);
        }
        let inode = self.inode(7)?;
        if self.disk.compat() & RESIZE == 0 {
            if inode[40..100].iter().any(|&b| b != 0) || long(&inode, 28) != 0 {
                let text = "Resize_inode not enabled, but the resize inode is non-zero.";
                self.hide(Problem::new(text).clear())?;
            }
            return Ok(true);
        }
        let reserved = word(&self.disk.sb, 206);
        let copies: Vec<usize> = (1..self.count())
            .map(|g| self.disk.copies(g))
            .filter_map(|c| c.descriptors.filter(|_| !c.single))
            .map(|(first, count)| first + count)
            .collect();
        let per = self.disk.size / 4;
        let double = long(&inode, 40 + 13 * 4);
        let sound = mode(&inode) >> 12 == 8
            && word(&inode, 26) != 0
            && (0..15).all(|i| i == 13 || long(&inode, 40 + i * 4) == 0)
            && (self.disk.first..self.disk.blocks).contains(&double);
        let sound = sound && {
            let first = self
                .disk
                .copies(0)
                .descriptors
                .map_or(0, |(first, count)| first + count);
            let table = self.block(double)?;
            let mut sound = true;
            for (i, pointer) in table.chunks_exact(4).enumerate() {
                let pointer = long(pointer, 0);
                let place =
                    (first..first + reserved).find(|b| (b - self.disk.first - 1) % per == i);
                sound &= pointer == place.unwrap_or(0);
                if let Some(at) = place.filter(|_| sound) {
                    let list = self.block(at)?;
                    sound &= list.chunks_exact(4).enumerate().all(|(k, b)| {
                        long(b, 0) == copies.get(k).map_or(0, |copy| copy + at - first)
                    });
                }
            }
            sound
        };
        if !sound {
            let problem = Problem::new("Resize inode not valid.").recreate();
            self.hide(problem)?;
        }
        Ok(sound)
    }

    /// Check what an inode says about itself. The answer says whether something
    /// links to it, so that its blocks count.
    fn fields(
        &mut self,
        n: usize,
        inode: &mut Vec<u8>,
        orphans: &mut Option<bool>,
    ) -> Result<bool> {
        let first = self.first_inode();
        if n == 1 {
            return self.bad_blocks(inode);
        }
        if n == 2 && (mode(inode) >> 12 != 4 || word(inode, 26) == 0) {
            // It is the first sign that the inodes of its group lie elsewhere.
            let problem = Problem::new("Root inode is not a directory.");
            self.give_up(problem.clear().stop())?;
            return Ok(word(inode, 26) != 0);
        }
        if n < first && n != 2 && !(n == 7 && self.disk.compat() & RESIZE != 0) {
            let journal = long(&self.disk.sb, 0xe0) == n;
            if !journal && inode[28..32].iter().chain(&inode[40..112]).any(|&b| b != 0) {
                if n == 8 {
                    // Its blocks stay its own.
                    let text = "Journal inode is not in use, but contains data.";
                    self.leave(Problem::new(text).clear())?;
                    return Ok(true);
                } else if n != 7 {
                    return Err(Error::other(format!(
                        "inode {n} is kept for a purpose of its own, and has blocks; the check ends here"
                    )));
                }
            }
            if !journal {
                return Ok(false);
            }
        }
        // Where only the count of links is wrong, that is set right with the others.
        if n >= first && !self.is_live(n, inode)? {
            if mode(inode) != 0 && long(inode, 20) == 0 {
                let text = format!("Deleted inode {n} has zero dtime.");
                if self.ask(Problem::new(text))? {
                    put32(inode, 20, self.time);
                    self.stage_inode(n, inode.clone())?;
                    return Ok(false);
                }
            }
            self.checksum(n, inode)?;
            return Ok(false);
        }
        let deleted = long(inode, 20);
        if deleted != 0 {
            // A small number there chains files that lost their last name.
            let mut done = false;
            if deleted < self.inodes() {
                let fix = match *orphans {
                    Some(fix) => fix,
                    None => {
                        let text = "Inodes that were part of a corrupted orphan linked list found.";
                        let fix = self.ask(Problem::new(text).stop())?;
                        *orphans.insert(fix)
                    }
                };
                let text = format!("Inode {n} was part of the orphaned inode list.");
                self.settled(&text, fix)?;
                done = fix;
            }
            if !done && n == 2 {
                let text = "Root inode has dtime set (probably due to old mke2fs).";
                done = self.ask(Problem::new(text))?;
            }
            if !done && (n == 2 || n >= first && self.orphan_file() != Some(n)) {
                let text = format!("Inode {n} is in use, but has dtime set.");
                done = self.ask(Problem::new(text))?;
            }
            if done {
                put32(inode, 20, 0);
                self.stage_inode(n, inode.clone())?;
                *inode = self.inode(n)?;
            }
        }
        if inode.len() > 128 {
            let extra = word(inode, 128);
            if extra != 0 && (extra < 4 || extra % 4 != 0 || extra > inode.len() - 128) {
                let text = format!("Inode {n} has a extra size ({extra}) which is invalid");
                if self.ask(Problem::new(text).line())? {
                    // As much as the volume wants in new inodes.
                    let want = word(&self.disk.sb, 0x15e);
                    let usual = if want == 0 { 32 } else { want };
                    let room = inode.len() - 128;
                    put(inode, 128, usual.min(room));
                    self.stage_inode(n, inode.clone())?;
                    *inode = self.inode(n)?;
                }
            }
        }
        Ok(true)
    }
    /// Whether an inode says that it is no file, or that it was deleted. A small
    /// number in the place of that time is the next one in the chain of orphans,
    /// and some of those are files that were being cut short.
    fn is_gone(&self, inode: &[u8]) -> bool {
        word(inode, 26) == 0 && (mode(inode) == 0 || long(inode, 20) > self.inodes())
    }
    /// Whether an inode is a file. One without links is, unless it has a time of
    /// deletion, when a directory names it, or one that cannot be read might. What
    /// its bitmap says does not count: a file kept by mistake can be deleted again,
    /// and one deleted by mistake is gone.
    pub fn is_live(&mut self, n: usize, inode: &[u8]) -> Result<bool> {
        if self.is_gone(inode) {
            return Ok(false);
        }
        if word(inode, 26) != 0 {
            return Ok(true);
        }
        let named = self.names()?;
        Ok(named[n] != 0 || named[0] != 0)
    }
    /// The first inode holds the blocks that are damaged on the device.
    fn bad_blocks(&mut self, inode: &[u8]) -> Result<bool> {
        if mode(inode) != 0 || word(inode, 26) != 0 || has_extents(inode) {
            self.hide(
                Problem::new("The bad block inode looks invalid.")
                    .clear()
                    .stop(),
            )?;
            return Ok(false);
        }
        for run in self.disk.map(self.f, 1, inode)? {
            let mut twice = None;
            self.blocks.claim(run.block, run.count, |run| {
                twice.get_or_insert(run.start);
            });
            if matches!(run.place, super::super::files::Use::Data(_)) {
                self.census.bad += run.count;
            }
            if let Some(b) = twice {
                let text = format!("Block {b} is damaged, and the filesystem needs it.");
                self.hide(Problem::new(text).line().relocate())?;
            }
        }
        Ok(false)
    }
    /// Give an inode a new checksum when nothing else was wrong with it.
    fn checksum(&mut self, n: usize, inode: &[u8]) -> Result<()> {
        if !self.disk.has_sums() || inode_sum(self.disk.seed, n, inode) == stored_sum(inode) {
            return Ok(());
        }
        let text = format!("Inode {n} passes checks, but checksum does not match inode.");
        if self.ask(Problem::new(text))? {
            self.stage_inode(n, inode.to_vec())?;
        }
        Ok(())
    }
    /// Check what belongs to an inode: its blocks, how many there are, its size,
    /// and its attributes.
    fn content(&mut self, n: usize, mut inode: Vec<u8>, resize: bool) -> Result<()> {
        let mut state = USED | kind(&inode);
        let (kind, mut flags) = (kind(&inode), long(&inode, 32));
        let before = inode.clone();
        self.nodes.set(n, state);
        self.nodes.say(n, word(&inode, 26));
        if self.unmarked(&inode) {
            let text = format!("Inode {n} missing EXTENT_FL, but is in extents format");
            if self.ask(Problem::new(text).line())? {
                flags |= EXTENT_MAP;
                put32(&mut inode, 32, flags);
            }
        }
        if self.orphan_file() == Some(n) {
            self.nodes.link(n);
        }
        flags = self.stray_flags(n, &mut inode)?;
        if flags & FOREIGN != 0 {
            let text = format!(
                "Inode {n} has flags (0x{flags:x}) of features that this filesystem does not have."
            );
            self.hide(Problem::new(text).line().clear())?;
            return Ok(());
        }
        if flags & 0x2000 != 0 {
            let text = format!("Inode {n} has imagic flag set.");
            if self.ask(Problem::new(text).clear().stop())? {
                flags &= !0x2000;
                put32(&mut inode, 32, flags);
            }
        }
        if flags & 0x30 != 0 && matches!(kind, 3..=7) {
            let text = format!(
                "Special (device/socket/fifo/symlink) file (inode {n}) has immutable\nor append-only flag set."
            );
            if self.ask(Problem::new(text).clear().ignored().small())? {
                put32(&mut inode, 32, flags & !0x30);
            }
        }
        if kind == 0 {
            // Its blocks cannot be told from anything else.
            self.nodes.set(n, state | ODD);
            if self.looks() {
                return self.said_blocks(n, &mut inode, 0);
            }
            let text = format!("Inode {n} has invalid mode (0{:o}).", mode(&inode));
            return self.hide(Problem::new(text).line().clear().stop());
        }
        self.inner_attributes(n, &inode)?;
        let own = self.attribute_block(n, &inode, &mut state)?;
        let mut walk = Walk::default();
        let link = kind == 7 && self.disk.fast_link(&inode).is_some();
        let short = kind == 7 && !has_extents(&inode) && self.held(&inode) == own;
        if matches!(kind, 1 | 2 | 7) && !link && !short {
            if has_extents(&inode) {
                if self.disk.incompat() & EXTENTS == 0 {
                    let text = format!(
                        "Inode {n} is in extent format, but superblock is missing EXTENTS feature"
                    );
                    self.hide(Problem::new(text).line())?;
                    return Ok(());
                }
                self.extent_blocks(n, &inode, &mut walk)?;
            } else {
                self.pointer_blocks(n, &inode, &mut walk)?;
            }
        }
        if walk.scattered && n != 7 {
            self.fragmented += 1;
        }
        self.take_census(n, &inode, walk.scattered);
        match kind {
            2 => {
                self.folders.push(Folder {
                    node: n,
                    above: 0,
                    parent: if n == 2 { 2 } else { 0 },
                });
            }
            7 => {
                if !self.is_link(&inode, link)? {
                    state |= ODD;
                }
            }
            3..=6 if flags & EXTENT_MAP != 0 => state |= ODD,
            _ => {}
        }
        self.large |= kind == 1 && length(&inode) >> 31 != 0;
        self.sizes(n, &mut inode, kind, &walk, own, resize)?;
        if self.strays(&inode).iter().any(|stray| stray.is_some()) {
            state |= ODD;
        }
        if flags & INDEX != 0 {
            self.index_flag(n, &mut inode, kind)?;
        }
        if kind == 1 && length(&inode) == 0 && walk.count == 0 && attribute_block(&inode) == 0 {
            let bare = inode.len() == 128 || {
                let at = 128 + word(&inode, 128);
                inode.get(at..at + 4).is_none_or(|m| long(m, 0) == 0)
            };
            if bare {
                state |= HOLLOW;
            }
        }
        self.nodes.set(n, state);
        if inode == before {
            self.checksum(n, &inode)
        } else {
            self.stage_inode(n, inode)
        }
    }
    fn take_census(&mut self, n: usize, inode: &[u8], scattered: bool) {
        let kind = usize::from(kind(inode));
        let own = n == 2 || n >= self.first_inode();
        let listed = self.orphan_file() != Some(n);
        let fast = self.disk.fast_link(inode).is_some();
        let census = &mut self.census;
        // The inode that has the room for more groups can be one.
        census.large += usize::from(kind == 1 && length(inode) >> 31 != 0);
        if has_extents(inode) {
            let depth = word(inode, 46);
            census.depths.resize(census.depths.len().max(depth + 1), 0);
            census.depths[depth] += 1;
        }
        if !own || !listed {
            return;
        }
        census.kinds[kind] += 1;
        census.fast += usize::from(kind == 7 && fast);
        census.scattered += usize::from(kind == 2 && scattered);
        if matches!(kind, 1 | 2 | 7) && !fast && !has_extents(inode) {
            for (i, count) in census.pointers.iter_mut().enumerate() {
                *count += usize::from(long(inode, 88 + i * 4) != 0);
            }
        }
    }
    /// Clear flags of features that the volume does not have, where the rest of
    /// the inode is as it would be without them. The answer is the flags left.
    fn stray_flags(&mut self, n: usize, inode: &mut [u8]) -> Result<usize> {
        let flags = long(inode, 32);
        let kind = kind(inode);
        let tree = word(inode, 40) == 0xf30a;
        let target = inode[40..100].iter().position(|&b| b == 0);
        let mut problems = Vec::new();
        if flags & ENCRYPTED != 0 {
            let text = format!("Inode {n} has encrypt flag but no encryption extended attribute.");
            problems.push((
                ENCRYPTED,
                Problem::new(text).line().verb("Clear flag", "CLEARED"),
            ));
        }
        if flags & CASELESS != 0 && kind == 2 {
            let path = self.path(n);
            let text = format!(
                "Directory {path} has the casefold flag, but the\ncasefold feature is not enabled."
            );
            problems.push((CASELESS, Problem::new(text).verb("Clear flag", "CLEARED")));
        }
        if flags & HOLDS_VALUE != 0 {
            // The kernel does not open such a file.
            let text = format!(
                "Inode {n} is marked as the value of an attribute, and the filesystem has no such inodes."
            );
            problems.push((
                HOLDS_VALUE,
                Problem::new(text).line().verb("Clear flag", "CLEARED"),
            ));
        }
        if flags & INLINE != 0 && flags & EXTENT_MAP != 0 && tree {
            let text = format!("Inode {n} has extent header but inline data flag is set.");
            problems.push((INLINE, Problem::new(text).line()));
        }
        if kind == 7 && flags & EXTENT_MAP != 0 && !tree && target == Some(long(inode, 4)) {
            let text = format!("Fast symlink {n} has EXTENT_FL set.");
            problems.push((EXTENT_MAP, Problem::new(text).clear()));
        }
        let mut left = flags;
        for (flag, problem) in problems {
            let cleared = self.ask(problem.stop())?;
            if cleared || self.looks() {
                left &= !flag;
            }
            if cleared {
                put32(inode, 32, left);
            }
        }
        Ok(left)
    }
    /// Whether an inode holds the root of a tree of extents, and does not say so.
    fn unmarked(&self, inode: &[u8]) -> bool {
        let root = &inode[40..100];
        matches!(kind(inode), 1 | 2)
            && !has_extents(inode)
            && self.disk.incompat() & EXTENTS != 0
            && word(root, 0) == 0xf30a
            && word(root, 4) == 4
            && word(root, 2) <= 4
            && word(root, 6) <= 5
    }
    /// Ask about the size and the count of blocks, when they are not what the
    /// blocks of the inode show.
    fn sizes(
        &mut self,
        n: usize,
        inode: &mut Vec<u8>,
        kind: u8,
        walk: &Walk,
        own: usize,
        resize: bool,
    ) -> Result<()> {
        if walk.broken && !self.looks() {
            return Ok(());
        }
        let size = self.disk.size;
        let said = long(inode, 4) | long(inode, 108) << 32;
        let special = matches!(kind, 3..=6);
        let whole = walk.end * size;
        let wrong = match kind {
            2 => said != whole,
            1 => {
                walk.written > 0 && said / size < walk.written - 1
                    || said > self.longest(has_extents(inode))
            }
            _ => special && said != 0,
        };
        let count = walk.count + own;
        let blocks = self.held(inode) != count
            || !self.whole_blocks(inode) && !long(inode, 28).is_multiple_of(size / 512);
        if n == 7 && !resize {
            return Ok(());
        }
        if (wrong || blocks) && !self.looks() && !self.confirmed(n, kind)? {
            let text = format!(
                "Inode {n} may have the wrong type: its size or its blocks do not fit, and its name does not confirm the type."
            );
            return self.hide(Problem::new(text).line().stop());
        }
        if wrong {
            let (text, right) = if special {
                (
                    format!("Special (device/socket/fifo) inode {n} has non-zero size."),
                    0,
                )
            } else {
                let right = if kind == 2 {
                    whole
                } else {
                    walk.written * size
                };
                (
                    format!("Inode {n}, i_size is {said}, should be {right}."),
                    right,
                )
            };
            if self.ask(Problem::new(text))? {
                put32(inode, 4, right & 0xffff_ffff);
                put32(inode, 108, right >> 32);
            }
        }
        if blocks {
            self.said_blocks(n, inode, count)?;
        }
        Ok(())
    }
    fn said_blocks(&mut self, n: usize, inode: &mut [u8], count: usize) -> Result<()> {
        let unit = if self.whole_blocks(inode) {
            1
        } else {
            self.disk.size / 512
        };
        let said = long(inode, 28) | word(inode, 0x74) << 32;
        if said != count * unit {
            let text = format!("Inode {n}, i_blocks is {said}, should be {}.", count * unit);
            if self.ask(Problem::new(text))? {
                self.hold(inode, count);
            }
        }
        Ok(())
    }
    /// How long a file can be. An extent counts its blocks in 32 bits.
    fn longest(&self, extents: bool) -> usize {
        if extents {
            return (self.disk.size << 32) - 1;
        }
        let per = self.disk.size / 4;
        (12 + per + per * per + per * per * per) * self.disk.size
    }
    /// One wrong bit turns a file into a socket, whose size and blocks would be
    /// cleared, and its data freed. What the type of a special file decides is
    /// repaired only if every name confirms the type. Of the others, a file and a
    /// symbolic link can stand for each other, whose blocks mean different things.
    fn confirmed(&mut self, n: usize, kind: u8) -> Result<bool> {
        if n < self.first_inode() || self.orphan_file() == Some(n) {
            return Ok(true);
        }
        if self.disk.incompat() & FILETYPE == 0 {
            return Ok(!matches!(kind, 3..=6));
        }
        let said = self.names()?[n];
        Ok(match kind {
            3..=6 => said == 1 << kind,
            7 => said & !(1 << 7 | 1) == 0,
            _ => said & 1 << 7 == 0,
        })
    }
    /// Which types the entries of all directories give each inode. That of inode 0
    /// says whether a directory could not be read.
    fn names(&mut self) -> Result<&[u8]> {
        if self.named.is_none() {
            self.named = Some(self.read_names()?);
        }
        Ok(self.named.as_deref().unwrap_or_default())
    }
    fn read_names(&mut self) -> Result<Vec<u8>> {
        let mut named = vec![0; self.inodes() + 1];
        // The inodes that are directories, or were.
        let mut found = vec![false; named.len()];
        let bytes = self.disk.inode_bytes();
        for g in 0..self.count() {
            let group = self.group(g);
            if group.says(INODES_UNUSED) {
                continue;
            }
            let table = self.run(group.table, self.disk.table)?;
            for (i, inode) in table.chunks_exact(bytes).take(self.disk.ipg).enumerate() {
                if kind(inode) != 2 {
                    continue;
                }
                let n = g * self.disk.ipg + i + 1;
                found[n] = true;
                if self.is_gone(inode) {
                    continue;
                }
                let mut entries = Vec::new();
                // What cannot be read names nothing.
                let Ok(runs) = self.disk.map(self.f, n, inode) else {
                    named[0] = 1;
                    continue;
                };
                for run in runs {
                    if !matches!(run.place, super::super::files::Use::Data(_)) {
                        continue;
                    }
                    for b in run.block..run.block + run.count {
                        let block = self.block(b)?;
                        if self.disk.listed(&block, false, &mut entries).is_err() {
                            named[0] = 1;
                        }
                    }
                }
                for entry in &entries {
                    // Its own "." does not show that anything leads to it.
                    if entry.inode == 0 || entry.inode == n {
                        continue;
                    }
                    if let Some(kinds) = named.get_mut(entry.inode) {
                        *kinds |= 1 << (entry.kind & 7);
                    }
                }
            }
        }
        // The names in one whose own type is damaged, or whose group says that it
        // was never used, are missing as well.
        if (1..named.len()).any(|n| named[n] & 1 << 2 != 0 && !found[n]) {
            named[0] = 1;
        }
        Ok(named)
    }
    /// Whether a symbolic link has a target that ends where its size says. One
    /// that fits in the inode belongs there.
    fn is_link(&mut self, inode: &[u8], short: bool) -> Result<bool> {
        let size = long(inode, 4);
        if size == 0 || long(inode, 108) != 0 {
            return Ok(false);
        }
        let ends = |target: &[u8]| target.iter().position(|&b| b == 0).unwrap_or(target.len());
        if short {
            return Ok(size < 60 && ends(&inode[40..100]) == size);
        }
        if size < 60 || size >= self.disk.size {
            return Ok(false);
        }
        let runs = self.disk.map(self.f, 0, inode).unwrap_or_default();
        let first = runs.iter().find_map(|run| match run.place {
            super::super::files::Use::Data(0) => Some(run.block),
            _ => None,
        });
        match first {
            Some(b) => Ok(ends(&self.block(b)?) == size),
            None => Ok(false),
        }
    }
    fn index_flag(&mut self, n: usize, inode: &mut Vec<u8>, kind: u8) -> Result<()> {
        let without = self.disk.compat() & INDEXES == 0;
        if kind == 2 && !without {
            let own = self.pages.iter().rev().take_while(|page| page.node == n);
            let first = own.last().filter(|page| page.index == 0).map(|p| p.block);
            return first.map_or(Ok(()), |first| self.index_root(n, inode, first));
        }
        let text = if kind == 2 {
            format!("Inode {n} has INDEX_FL flag set on filesystem without htree support.")
        } else {
            format!("Inode {n} has INDEX_FL flag set but is not a directory.")
        };
        if self.ask(Problem::new(text).line().index())? {
            let flags = long(inode, 32) & !INDEX;
            put32(inode, 32, flags);
            if kind == 2 {
                self.stage_inode(n, inode.clone())?;
                self.flatten(n)?;
            }
        }
        Ok(())
    }

    /// Note blocks that an inode uses, unless they cannot be its own.
    fn claim(&mut self, block: usize, count: usize) {
        let twice = &mut self.twice;
        self.blocks.claim(block, count, |run| {
            twice.claim(run.start, run.len(), |_| {})
        });
    }
    fn exists(&self, block: usize, count: usize) -> bool {
        block >= self.disk.first.max(1)
            && block
                .checked_add(count)
                .is_some_and(|end| end <= self.disk.blocks)
    }
    fn pointer_blocks(&mut self, n: usize, inode: &[u8], walk: &mut Walk) -> Result<()> {
        let per = self.disk.size / 4;
        let mut first = 0;
        for i in 0usize..15 {
            let depth = i.saturating_sub(11);
            self.follow(n, long(inode, 40 + i * 4), depth, first, walk)?;
            first += per.pow(depth as u32);
        }
        Ok(())
    }
    fn follow(
        &mut self,
        n: usize,
        block: usize,
        depth: usize,
        first: usize,
        walk: &mut Walk,
    ) -> Result<()> {
        if block == 0 {
            return Ok(());
        }
        if !self.exists(block, 1) {
            if !walk.broken {
                walk.broken = true;
                self.hide(
                    Problem::new(format!("Inode {n} has illegal block(s)."))
                        .clear()
                        .stop(),
                )?;
            }
            let what = match depth {
                0 => format!("Illegal block #{first} ({block})"),
                1 => format!("Illegal indirect block ({block})"),
                2 => format!("Illegal double indirect block ({block})"),
                _ => format!("Illegal triple indirect block ({block})"),
            };
            return self.settled(&format!("{what} in inode {n}."), false);
        }
        self.claim(block, 1);
        walk.run(block, 1);
        if depth == 0 {
            self.data(n, first, block, 1, walk);
            walk.written = walk.end;
            return Ok(());
        }
        // A block of pointers that something else uses too could lead back here.
        if self.twice.has(block) && !(n == 7 && depth == 1) {
            walk.broken = true;
            self.tally.hidden = true;
            return Ok(());
        }
        let span = (self.disk.size / 4).pow(depth as u32 - 1);
        let pointers = self.block(block)?;
        for (i, pointer) in pointers.chunks_exact(4).enumerate() {
            let pointer = long(pointer, 0);
            if pointer != 0 {
                self.follow(n, pointer, depth - 1, first + i * span, walk)?;
            }
        }
        Ok(())
    }
    /// Note blocks of the file itself, which for a directory are looked at later.
    fn data(&mut self, n: usize, first: usize, block: usize, count: usize, walk: &mut Walk) {
        let gap = walk.end..first;
        walk.end = first + count;
        if self.nodes.state(n) & KIND == 2 {
            // A few of many missing blocks say enough.
            self.pages.extend(gap.take(16).map(|index| Page {
                node: n,
                index,
                block: 0,
                count: 1,
            }));
            let alone = if first == 0 { 1 } else { count };
            for (at, count) in [(0, alone), (alone, count - alone)] {
                let (index, block) = (first + at, block + at);
                match self.pages.last_mut() {
                    _ if count == 0 => {}
                    Some(last)
                        if last.node == n
                            && last.index > 0
                            && last.index + last.count == index
                            && last.block + last.count == block =>
                    {
                        last.count += count;
                    }
                    _ => self.pages.push(Page {
                        node: n,
                        index,
                        block,
                        count,
                    }),
                }
            }
        }
    }
    fn extent_blocks(&mut self, n: usize, inode: &[u8], walk: &mut Walk) -> Result<()> {
        let root = &inode[40..100];
        let (count, room, depth) = (word(root, 2), word(root, 4), word(root, 6));
        if word(root, 0) != 0xf30a || !(1..=4).contains(&room) || count > room || depth > 5 {
            walk.broken = true;
            let text = format!("Inode {n} has corrupt extent header.");
            return self.hide(Problem::new(text).clear_inode().stop());
        }
        let seed = self.seed(n, inode);
        self.node(n, root, (0, depth), seed, walk)
    }
    /// Go through a node of a tree of extents, so many steps from the root and
    /// from the leaves.
    fn node(
        &mut self,
        n: usize,
        node: &[u8],
        (level, depth): (usize, usize),
        seed: u32,
        walk: &mut Walk,
    ) -> Result<()> {
        for entry in node[12..].chunks_exact(12).take(word(node, 2)) {
            let first = long(entry, 0);
            if depth == 0 {
                self.extent(n, entry, walk)?;
                continue;
            }
            let at = long(entry, 4) | word(entry, 8) << 32;
            let child = if self.exists(at, 1) && !self.blocks.has(at) {
                self.claim(at, 1);
                walk.count += 1;
                self.block(at)?
            } else {
                vec![0; self.disk.size]
            };
            let (count, room) = (word(&child, 2), word(&child, 4));
            let end = 12 + 12 * room;
            if word(&child, 0) != 0xf30a
                || count > room
                || count == 0
                || end + 4 > child.len()
                || word(&child, 6) != depth - 1
            {
                walk.broken = true;
                let text = format!("Inode {n} has an invalid extent node (blk {at}, lblk {first})");
                self.hide(Problem::new(text).line().clear().stop())?;
                continue;
            }
            let below = long(&child, 12);
            if below != first {
                let text = format!(
                    "Interior extent node level {level} of inode {n}:\nLogical start {first} does not match logical start {below} at next level."
                );
                self.leave(Problem::new(text).stop())?;
            }
            let broken = std::mem::replace(&mut walk.broken, false);
            self.node(n, &child, (level + 1, depth - 1), seed, walk)?;
            let sound = !walk.broken;
            walk.broken |= broken;
            if sound
                && self.disk.has_sums()
                && crc32c(seed, &child[..end]) as usize != long(&child, end)
            {
                let last = &child[12 * count..];
                let (what, place, len) = if depth == 1 {
                    let length = word(last, 4);
                    (
                        "extent",
                        long(last, 8) | word(last, 6) << 32,
                        if length > 0x8000 {
                            length - 0x8000
                        } else {
                            length
                        },
                    )
                } else {
                    ("extent", long(last, 4) | word(last, 8) << 32, 0)
                };
                let text = format!(
                    "Inode {n} extent block passes checks, but checksum does not match {what}\n\t(logical block {}, physical block {place}, len {len})",
                    long(last, 0)
                );
                if self.ask(Problem::new(text).line().quiet())? {
                    self.stage_node(at, child, seed);
                }
            }
        }
        Ok(())
    }
    fn extent(&mut self, n: usize, entry: &[u8], walk: &mut Walk) -> Result<()> {
        let (first, length) = (long(entry, 0), word(entry, 4));
        let block = long(entry, 8) | word(entry, 6) << 32;
        // More than 32768 stands for an extent that was never written.
        let unwritten = length > 0x8000;
        let count = if unwritten { length - 0x8000 } else { length };
        let wrong = if count == 0 {
            Some(format!(
                "Inode {n} has zero length extent\n\t(invalid logical block {first}, physical block {block})"
            ))
        } else if !self.exists(block, count)
            || first + count > 0xffff_ffff
            // A file with more blocks than there are leads to some again and again.
            || walk.count + count > self.disk.blocks
        {
            Some(format!(
                "Inode {n} has an invalid extent\n\t(logical block {first}, invalid physical block {block}, len {count})"
            ))
        } else if first < walk.end {
            Some(format!(
                "Inode {n} has out of order extents\n\t(invalid logical block {first}, physical block {block}, len {count})"
            ))
        } else {
            None
        };
        if let Some(text) = wrong {
            walk.broken = true;
            return self.hide(Problem::new(text).line().clear().stop());
        }
        self.claim(block, count);
        walk.run(block, count);
        self.data(n, first, block, count, walk);
        if !unwritten {
            walk.written = walk.end;
        }
        Ok(())
    }

    /// Check the attributes behind the fields of a large inode.
    fn inner_attributes(&mut self, n: usize, inode: &[u8]) -> Result<()> {
        if inode.len() <= 128 {
            return Ok(());
        }
        let at = 128 + word(inode, 128);
        if at + 8 > inode.len() || at % 4 != 0 || long(inode, at) != ATTRIBUTES {
            return Ok(());
        }
        let problem = match flaw(inode, at + 4, at + 4) {
            None => return Ok(()),
            Some(Flaw::Size(size)) => Problem::new(format!(
                "Extended attribute in inode {n} has a value size ({size}) which is invalid"
            ))
            .line(),
            Some(Flaw::Room) => Problem::new(format!(
                "Inode {n} extended attribute is corrupt (allocation collision)."
            )),
        };
        self.leave(problem.clear().stop())
    }
    /// Check the block of attributes that an inode names, and say how many
    /// blocks it adds.
    fn attribute_block(&mut self, n: usize, inode: &[u8], state: &mut u8) -> Result<usize> {
        let at = if self.disk.incompat() & WIDE != 0 {
            attribute_block(inode)
        } else {
            long(inode, 104)
        };
        if at == 0 {
            return Ok(0);
        }
        if !self.exists(at, 1) {
            *state |= ODD;
            return Ok(0);
        }
        if let Some(shared) = self.shared.get_mut(&at) {
            shared.found += 1;
            return Ok(1);
        }
        self.claim(at, 1);
        let block = self.block(at)?;
        let problem = if long(&block, 0) != ATTRIBUTES {
            Some(Problem::new(format!(
                "Inode {n} has a bad extended attribute block {at}."
            )))
        } else if long(&block, 8) != 1 {
            Some(Problem::new(format!(
                "Extended attribute block {at} has h_blocks > 1."
            )))
        } else if flaw(&block, 32, 0).is_some() {
            Some(Problem::new(format!(
                "Extended attribute block {at} is corrupt (allocation collision)."
            )))
        } else {
            None
        };
        if let Some(problem) = problem {
            self.leave(problem.clear().stop())?;
            return Ok(1);
        }
        if self.disk.has_sums() && self.attribute_sum(at, &block) != long(&block, 16) {
            let text = format!(
                "Inode {n} extended attribute block {at} passes checks, but checksum does not match block."
            );
            if self.ask(Problem::new(text))? {
                self.stage_attributes(at, block.clone());
            }
        }
        self.shared.insert(
            at,
            Shared {
                said: long(&block, 4),
                found: 1,
            },
        );
        Ok(1)
    }
    /// Compare how many inodes share each block of attributes with what it says.
    fn shared_attributes(&mut self) -> Result<()> {
        let wrong: Vec<_> = self
            .shared
            .iter()
            .filter(|(_, shared)| shared.said != shared.found)
            .map(|(&at, shared)| (at, shared.said, shared.found))
            .collect();
        for (at, said, found) in wrong {
            let text = format!(
                "Extended attribute block {at} has reference count {said}, should be {found}."
            );
            // An inode that could not be read may share the block as well.
            if self.tally.hidden && !self.looks() {
                return Ok(());
            }
            if self.ask(Problem::new(text).stop())? {
                let mut block = self.block(at)?;
                put32(&mut block, 4, found);
                self.stage_attributes(at, block);
            }
        }
        Ok(())
    }
    /// List the inodes that use blocks which something else uses too.
    fn claimed_twice(&mut self) -> Result<()> {
        let blocks = self.twice.len();
        if blocks == 0 {
            return Ok(());
        }
        self.multiply_claimed()?;
        let own = (0..self.count()).any(|g| {
            let mut ranges = self.own(g).into_iter();
            ranges.any(|range| !self.twice.within(range).is_empty())
        });
        if own && !self.looks() {
            // A group that names the wrong place would have a file overwritten.
            self.forget();
        }
        let text = format!("{blocks} block(s) are claimed by more than one inode.");
        // A repair of one could damage the other.
        self.hide(Problem::new(text).line().clone_blocks().stop())?;
        if own && !self.looks() {
            self.say("The filesystem itself needs some of them, so nothing is changed.")?;
        }
        Ok(())
    }
    fn multiply_claimed(&mut self) -> Result<()> {
        self.say(
            "\nRunning additional passes to resolve blocks claimed by more than one inode...",
        )?;
        self.say("Pass 1B: Rescanning for multiply-claimed blocks")?;
        for g in 0..self.count() {
            for i in 0..self.nodes.known(g) {
                let n = g * self.disk.ipg + i + 1;
                let state = self.nodes.state(n);
                if state & USED == 0 || !matches!(state & KIND, 1 | 2 | 7) {
                    continue;
                }
                let inode = self.inode(n)?;
                let at = attribute_block(&inode);
                let runs = self.disk.map(self.f, n, &inode).unwrap_or_default();
                let used = runs.iter().map(|run| run.block..run.block + run.count);
                let mut own: Vec<std::ops::Range<usize>> = Vec::new();
                for range in std::iter::once(at..at + 1).chain(used) {
                    for shared in self.twice.within(range) {
                        match own.last_mut() {
                            Some(last) if last.end == shared.start => last.end = shared.end,
                            _ => own.push(shared),
                        }
                    }
                }
                if own.is_empty() {
                    continue;
                }
                let mut text = format!("Multiply-claimed block(s) in inode {n}:");
                for run in own {
                    let last = run.end - 1;
                    text += &match run.len() {
                        1 => format!(" {last}"),
                        2 => format!(" {} {last}", run.start),
                        _ => format!(" {}--{last}", run.start),
                    };
                }
                self.say(&text)?;
            }
        }
        Ok(())
    }
}

#[test]
fn values_of_attributes_do_not_overlap() {
    // Two entries with names of one byte, and their values at the end.
    let mut block = vec![0; 256];
    for (at, place, size) in [(32, 252, 4), (52, 240, 12)] {
        block[at] = 1;
        block[at + 1] = 1;
        put(&mut block, at + 2, place);
        put32(&mut block, at + 8, size);
        block[at + 16] = b'a';
    }
    assert!(flaw(&block, 32, 0).is_none());
    put32(&mut block, 60, 13);
    assert!(matches!(flaw(&block, 32, 0), Some(Flaw::Room)));
    put32(&mut block, 60, 500);
    assert!(matches!(flaw(&block, 32, 0), Some(Flaw::Size(500))));
    put32(&mut block, 60, 12);
    // A value inside the list of entries, and a list without an end.
    put(&mut block, 54, 60);
    assert!(matches!(flaw(&block, 32, 0), Some(Flaw::Room)));
    assert!(matches!(flaw(&[1; 256], 32, 0), Some(Flaw::Room)));
}
