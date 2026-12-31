//! The moment when a volume gets inodes or descriptors of another size, or inodes other
//! numbers. Many blocks change with it, and no order of writes to them keeps the volume whole
//! at each moment. So a copy of what the volume will be goes to free blocks first: the new
//! superblock with all new descriptors, or with the list of the inodes and their new numbers.
//! Then the superblock in use names that copy, and one more write takes its magic number out.
//! From there on nothing mounts the volume, and a check that finds the mark does what is left,
//! however much was done before. The superblock in use comes last again.
use super::super::files::{extra, is_directory, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::copies::{descriptors, flaw, needs, Loaded, ANY};
use super::folders::entry;
use super::resize::NO_ROOM;
use super::sums::{lives, STEP};
use super::values::renamed;
use super::volume::Volume;
use crate::crc::crc32c;
use std::collections::BTreeSet;
use std::ops::Range;

/// The mark lies where ext4 has kept nothing so far: its name, the checksum of the copy, how
/// many inodes get other numbers, how many runs of blocks the copy has, and those runs.
const MARK: usize = 0x284;
const NAME: &[u8; 8] = b"WLswitch";
const RUNS: usize = MARK + 20;
const RUN: usize = 12;
pub(super) const MOST: usize = (SUM - RUNS) / RUN;
const SUM: usize = 1020;

/// The numbers that inodes get.
pub(super) type Numbers = BTreeMap<usize, usize>;

/// Whether the superblock in use has the mark, even if the rest of it is damaged.
pub(super) fn is_marked(sb: &[u8]) -> bool {
    word(sb, 56) == 0 && has_mark(sb)
}
fn has_mark(sb: &[u8]) -> bool {
    sb[MARK..].starts_with(NAME)
}
/// Take out a mark that never counted: the change was cut short between the two writes that
/// `begin_switch` ends with.
pub(super) fn unmark(sb: &mut [u8]) {
    if has_mark(sb) {
        sb[MARK..SUM].fill(0);
        if long(sb, 100) & METADATA_SUMS == 0 {
            put32(sb, SUM, 0);
        }
    }
}
/// The checksum of a copy, which also counts what the superblock in use says in its first half.
/// Whoever mounts the volume writes there, so that an old mark means nothing after that.
fn copy_sum(sb: &[u8], copy: &[u8]) -> usize {
    crc32c(crc32c(u32::MAX, &sb[..512]), copy) as usize
}
/// A superblock with its magic number and the mark.
pub(super) fn marked(sb: &[u8], copy: &[u8], runs: &[Range<usize>], numbers: usize) -> Vec<u8> {
    let mut sb = sb.to_vec();
    sb[MARK..SUM].fill(0);
    sb[MARK..MARK + 8].copy_from_slice(NAME);
    let sum = copy_sum(&sb, copy);
    put32(&mut sb, MARK + 8, sum);
    put32(&mut sb, MARK + 12, numbers);
    put32(&mut sb, MARK + 16, runs.len());
    for (run, place) in runs.iter().zip(sb[RUNS..].chunks_exact_mut(RUN)) {
        put32(place, 0, run.start);
        put32(place, 4, run.start >> 32);
        put32(place, 8, run.len());
    }
    let sum = superblock_sum(&sb);
    put32(&mut sb, SUM, sum);
    sb
}

/// The runs that a mark names, as many as it can have, and how many numbers its copy holds.
pub(super) fn parts(sb: &[u8]) -> (Vec<Range<usize>>, usize) {
    let count = long(sb, MARK + 16).min(MOST);
    let runs = sb[RUNS..].chunks_exact(RUN).take(count).map(|run| {
        let at = long(run, 0) | long(run, 4) << 32;
        at..at + long(run, 8)
    });
    (runs.collect(), long(sb, MARK + 12))
}

/// The volume that a cut change was about to make, if there is one with a whole copy. Whoever
/// made the image can have written the mark, so that each part of it is looked at. If one is
/// wrong, there is no mark, and the copies of the superblock have to do.
pub(super) fn pending(f: &mut File) -> Result<Option<Loaded>> {
    let sb = read(f, 1024, 1024)?;
    if !is_marked(&sb) {
        return Ok(None);
    }
    Ok(led_to(f, sb).unwrap_or(None))
}
fn led_to(f: &mut File, mut sb: Vec<u8>) -> Result<Option<Loaded>> {
    // Only the magic number is missing of the superblock of the old form.
    put(&mut sb, 56, 0xef53);
    if superblock_sum(&sb) != long(&sb, SUM) {
        return Ok(None);
    }
    let (sum, count) = (long(&sb, MARK + 8), long(&sb, MARK + 16));
    let (runs, numbers) = parts(&sb);
    let mut old = Disk::of(sb.clone(), ANY)?;
    old.hold(f)?;
    let end = old.blocks.min(old.held);
    let inside = |run: &Range<usize>| old.first <= run.start && !run.is_empty() && run.end <= end;
    if runs.is_empty() || count > MOST || !runs.iter().all(inside) {
        return Ok(None);
    }

    // Its first block says how long all of it is.
    let size = old.size;
    let mut disk = Disk::of(read(f, runs[0].start * size, 1024)?, ANY)?;
    disk.hold(f)?;
    let form = |disk: &Disk| {
        let shape = [disk.size, disk.first, disk.per, disk.ipg, disk.ratio];
        (shape, disk.blocks, disk.count, disk.sb[104..120].to_vec())
    };
    let switches = (disk.inode_bytes(), disk.desc) != (old.inode_bytes(), old.desc);
    let inodes = long(&disk.sb, 0);
    if form(&disk) != form(&old) || switches == (numbers > 0) || numbers > inodes {
        return Ok(None);
    }
    let len = if switches {
        disk.count * disk.desc
    } else {
        numbers * 8
    };
    if runs.iter().map(Range::len).sum::<usize>() != 1 + len.div_ceil(size) {
        return Ok(None);
    }
    // Neither form has anything there. The first descriptors can be half those of the old form
    // and half those of the new one by now, so that only the new ones say where the bitmaps and
    // the inodes are. Where the numbers of inodes change, both forms have the same.
    let mut busy = needs(&old);
    for run in needs(&disk).within(disk.first..disk.blocks) {
        busy.claim(run.start, run.len(), |_| {});
    }
    let mut twice = false;
    for run in &runs {
        busy.claim(run.start, run.len(), |_| twice = true);
    }
    if twice {
        return Ok(None);
    }
    let mut copy = Vec::new();
    for run in &runs {
        copy.extend(read(f, run.start * size, run.len() * size)?);
    }
    if copy_sum(&sb, &copy) != sum {
        return Ok(None);
    }
    let mut table = copy.split_off(size);
    table.truncate(len);
    let mut moved = Numbers::new();
    if !switches {
        let pairs = table.chunks_exact(8);
        moved.extend(pairs.map(|pair| (long(pair, 0), long(pair, 4))));
        table = descriptors(f, &disk, None)?;
    }
    if flaw(&disk, &table).is_some() {
        return Ok(None);
    }
    for (g, bytes) in table.chunks_exact(disk.desc).enumerate() {
        let group = disk.described(g, bytes);
        for (at, count) in [
            (group.block_map, 1),
            (group.inode_map, 1),
            (group.table, disk.table),
        ] {
            busy.claim(at, count, |_| twice = true);
        }
    }
    if twice || moved.len() != numbers || !are_moved(f, &disk, &table, &moved)? {
        return Ok(None);
    }
    Ok(Some(Loaded {
        disk,
        table,
        copy: None,
        old: false,
        switch: Some(moved),
    }))
}
/// Whether these inodes can be about to get these numbers. All of them lie past the new end,
/// and each new number has a copy of the inode, which says that it was deleted until it takes
/// the place of the old one. So no number of another file is ever written over. Without
/// numbers, the root must be where the new form has it.
fn are_moved(f: &mut File, disk: &Disk, table: &[u8], moved: &Numbers) -> Result<bool> {
    let mut inode = |n: usize| {
        let (g, i) = ((n - 1) / disk.ipg, (n - 1) % disk.ipg);
        let bytes = disk.inode_bytes();
        let table = disk
            .described(g, &table[g * disk.desc..][..disk.desc])
            .table;
        read(f, table * disk.size + i * bytes, bytes)
    };
    let root = inode(2)?;
    if !lives(&root) || !is_directory(&root) {
        return Ok(false);
    }
    let (Some(least), Some(&most)) = (moved.keys().next(), moved.values().max()) else {
        return Ok(true);
    };
    let first = if long(&disk.sb, 76) == 0 {
        11
    } else {
        long(&disk.sb, 84)
    };
    // The new end is that of a group.
    let end = most.next_multiple_of(disk.ipg);
    let targets: BTreeSet<_> = moved.values().copied().collect();
    if *least <= end
        || moved.keys().any(|&n| n > long(&disk.sb, 0))
        || targets.len() != moved.len()
        || targets.first().is_none_or(|&to| to < first.max(3))
    {
        return Ok(false);
    }
    // The mode, the owner, the size, the times, and the generation stay, and so does the group.
    let what = |inode: &[u8]| {
        let parts = [0..20, 24..26, 100..104];
        parts.map(|part| inode[part].to_vec())
    };
    for (&n, &to) in moved {
        let (old, new) = (inode(n)?, inode(to)?);
        if what(&old) != what(&new) || !lives(&old) && !lives(&new) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Volume<'_> {
    /// Take free blocks for a copy with so many bytes behind the superblock. Those of `past`
    /// lie behind the new end, and are free for as long as the copy counts.
    pub(super) fn room_for_copy(
        &mut self,
        bytes: usize,
        end: usize,
        past: &[Range<usize>],
    ) -> Result<Vec<Range<usize>>> {
        let mut left = 1 + bytes.div_ceil(self.disk.size);
        let mut runs = Vec::new();
        if past.iter().map(ExactSizeIterator::len).sum::<usize>() >= left {
            for run in past {
                let run = run.start..run.end.min(run.start + left);
                left -= run.len();
                runs.push(run);
                if left == 0 {
                    return Ok(runs);
                }
            }
        }
        while left > 0 {
            let room = self.free.as_mut().and_then(|room| room.take(end, left));
            let run = room.filter(|_| runs.len() < MOST).ok_or(NO_ROOM)?;
            left -= run.len();
            runs.push(run);
        }
        Ok(runs)
    }
    /// Write the copy of what the volume will be, and have the superblock in use lead there.
    /// The answer is what its blocks held, which goes back once the copy does not count any more.
    pub(super) fn begin_switch(
        &mut self,
        runs: &[Range<usize>],
        moved: &Numbers,
    ) -> Result<Vec<(usize, Vec<u8>)>> {
        let size = self.disk.size;
        for run in runs {
            // This would destroy files, whatever led to it.
            assert!(
                self.is_free_now(run.clone()),
                "the copy would lie on blocks that are in use"
            );
            if let Some(busy) = &mut self.busy {
                busy.claim(run.start, run.len(), |_| {});
            }
        }
        let mut held = Vec::new();
        for at in runs.iter().cloned().flatten() {
            held.push((at, read(self.f, at * size, size)?));
        }
        let state = word(&self.disk.sb, 58);
        put(&mut self.disk.sb, 58, state & !1 | 2);
        self.seal();
        let mut copy = self.disk.sb.clone();
        put(&mut self.disk.sb, 58, state);
        copy.resize(size, 0);
        if moved.is_empty() {
            copy.extend(&self.table);
        }
        for (&n, &to) in moved {
            copy.extend([n, to].iter().flat_map(|&n| (n as u32).to_le_bytes()));
        }
        copy.resize(copy.len().next_multiple_of(size), 0);
        let places = runs.iter().cloned().flatten();
        let blocks = places.zip(copy.chunks_exact(size).map(<[u8]>::to_vec));
        self.write_blocks(blocks.collect())?;

        // The first write changes only the second half of the superblock that is there, and the
        // second one only the magic number. A disk writes a sector whole or not at all, also
        // one of 512 bytes, so that there is always either the old form or the mark.
        let sb = read(self.f, 1024, 1024)?;
        let mut sb = marked(&sb, &copy, runs, moved.len());
        let at = 1024 / size;
        self.keep([at..at + 1])?;
        write(self.f, 1024, &sb)?;
        settle(self.f)?;
        put(&mut sb, 56, 0);
        write(self.f, 1024, &sb)?;
        settle(self.f)?;
        Ok(held)
    }
    /// Do what is left of a change that was cut short, and then write the superblock. The
    /// bitmaps are made again by the check that follows. One that only looks sees the new
    /// numbers of inodes in memory.
    pub(super) fn end_switch(&mut self, moved: &Numbers) -> Result<()> {
        let looks = self.looks();
        if !looks {
            self.is_ours()?;
        }
        if !moved.is_empty() {
            self.renumber(moved)?;
        }
        if looks {
            // Nothing mounts the volume as it is.
            self.tally.errors = true;
            return Ok(());
        }
        if moved.is_empty() {
            self.write_descriptors()?;
        }
        self.write_superblock()?;
        settle(self.f)?;
        self.reload()?;
        (self.tally.modified, self.tally.repaired) = (true, true);
        Ok(())
    }
    /// Write all descriptors, and all copies that groups hold of them and of the superblock.
    fn write_descriptors(&mut self) -> Result<()> {
        let (size, each) = (self.disk.size, self.disk.size / self.disk.desc);
        for g in (0..self.count()).rev() {
            let copies = self.disk.copies(g);
            let (first, count) = copies.descriptors.unwrap_or_default();
            let i = if copies.single { g / each } else { 0 };
            let parts = self.table.chunks(size).skip(i).take(count);
            let parts = parts.enumerate().map(|(k, part)| {
                let mut block = part.to_vec();
                block.resize(size, 0);
                (first + k, block)
            });
            let mut blocks: Vec<_> = parts.collect();
            if g > 0 {
                blocks.extend(self.copy_of_superblock(g));
            }
            self.write_blocks(blocks)?;
        }
        Ok(())
    }

    /// Have the copies of inodes take the place of those that they were made from. Each step
    /// can be done again when it was done before.
    pub(super) fn renumber(&mut self, moved: &Numbers) -> Result<()> {
        // A copy says that it was deleted until now.
        for (&n, &to) in moved {
            let old = self.inode(n)?;
            if lives(&old) {
                self.edit_inode(to, |inode| {
                    inode[26..28].copy_from_slice(&old[26..28]);
                    inode[20..24].copy_from_slice(&old[20..24]);
                })?;
            }
        }
        self.write_step()?;
        self.lead_all(moved)?;
        self.write_step()?;
        // Nothing leads to the old ones any more, and a check must not take them for others
        // that have the same blocks.
        for &n in moved.keys() {
            self.delete(n)?;
        }
        self.write_step()
    }
    /// Have an inode say that it was deleted.
    pub(super) fn delete(&mut self, n: usize) -> Result<()> {
        let time = self.time;
        self.edit_inode(n, |inode| {
            put(inode, 26, 0);
            put32(inode, 20, time);
        })
    }
    /// Write what is staged, unless this only looks.
    fn write_step(&mut self) -> Result<()> {
        if self.looks() {
            return Ok(());
        }
        let blocks = std::mem::take(&mut self.disk.staged);
        self.write_blocks(blocks.into_iter().collect())
    }
    /// Have all names and all attributes lead to the new numbers. Past the inodes that stay
    /// there are only those that moved.
    fn lead_all(&mut self, moved: &Numbers) -> Result<()> {
        let last = moved.keys().next().map_or(0, |n| n - 1);
        let (ipg, bytes, size) = (self.disk.ipg, self.disk.inode_bytes(), self.disk.size);
        let values = self.disk.incompat() & EA_INODES != 0;
        let (mut data, mut done) = (Vec::new(), BTreeSet::new());
        for g in 0..last.div_ceil(ipg) {
            let count = (self.ever_used(g) * bytes).div_ceil(size);
            let table = self.group(g).table;
            for at in (0..count).step_by(STEP / size) {
                self.run_into(table + at, (STEP / size).min(count - at), &mut data)?;
                let first = g * ipg + at * size / bytes + 1;
                for (i, inode) in data.chunks_exact(bytes).enumerate() {
                    if first + i > last || !lives(inode) {
                        continue;
                    }
                    if is_directory(inode) {
                        self.lead_folder(first + i, inode, moved)?;
                    }
                    if values {
                        self.lead_values(first + i, moved, &mut done)?;
                    }
                }
                if self.disk.staged.len() > STEP / size {
                    self.write_step()?;
                }
            }
        }
        Ok(())
    }
    fn lead_folder(&mut self, n: usize, inode: &[u8], moved: &Numbers) -> Result<()> {
        // The check that follows says what is wrong with one that cannot be read.
        let blocks = self.data_blocks(inode, n).unwrap_or_default();
        let seed = self.seed(n, inode);
        for at in blocks {
            let mut b = self.block(at)?;
            if lead_to(&mut b, moved) {
                self.stage_page(at, b, seed)?;
            }
        }
        Ok(())
    }
    /// The same for attributes whose values have inodes.
    fn lead_values(&mut self, n: usize, moved: &Numbers, done: &mut BTreeSet<usize>) -> Result<()> {
        let mut inode = self.inode(n)?;
        let inner = 128 + extra(&inode).unwrap_or(inode.len());
        let has = |inode: &[u8]| inode.get(inner..inner + 4).map(|m| long(m, 0));
        if has(&inode) == Some(ATTRIBUTES) && renamed(&mut inode, inner + 4, moved) {
            self.stage_inode(n, inode.clone())?;
        }
        if let Some(at) = self.attributes_at(&inode).filter(|&at| done.insert(at)) {
            let mut block = self.block(at)?;
            if renamed(&mut block, 32, moved) {
                self.stage_attributes(at, block);
            }
        }
        Ok(())
    }
}
/// Have the entries of a block lead to the inodes that others became.
pub(super) fn lead_to(b: &mut [u8], moved: &Numbers) -> bool {
    let (mut at, mut changed) = (0, false);
    while let Some((n, length, _)) = entry(b, at) {
        if let Some(&to) = moved.get(&n) {
            put32(b, at, to);
            changed = true;
        }
        at += length;
    }
    changed
}
