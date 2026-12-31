//! The moment when a volume gets inodes or descriptors of another size, or inodes other
//! numbers. Many blocks change with it, and no order of writes to them keeps the volume whole
//! at each moment. So a copy of what the volume will be goes to free blocks first: the new
//! superblock with all new descriptors, or with the list of the inodes and their new numbers.
//! Then the superblock in use names that copy, and one more write takes its magic number out.
//! From there on nothing mounts the volume, and a check that finds the mark does what is left,
//! however much was done before. The superblock in use comes last again.
//!
//! The mark also says how far the writes are, so that the volume is not lost with the copy:
//! first the old form is still whole, and then the backups have all of the new one.
use super::super::files::{extra, is_directory, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::copies::{descriptors, flaw, needs, Loaded, ANY};
use super::folders::entry;
use super::resize::NO_ROOM;
use super::sums::{lives, STEP};
use super::values::renamed;
use super::volume::Volume;
use crate::{crc::crc32c, CUT};
use std::collections::BTreeSet;
use std::ops::Range;

/// The mark lies where ext4 keeps nothing, by the kernel.org ext4 documentation, and leaves
/// the first of those bytes to fields that come later: its name, its own checksum, that of
/// the copy, how many inodes get other numbers, how many runs of blocks the copy has, how far
/// the writes are, and those runs.
const MARK: usize = CUT.0;
const NAME: &[u8; 8] = CUT.1;
const RUNS: usize = MARK + 24;
const RUN: usize = 12;
pub(super) const MOST: usize = (SUM - RUNS) / RUN;
const SUM: usize = 1020;

/// All of the old form is on the disk, and the superblock in use belongs to it. Where inodes
/// get other numbers, that stays so.
pub(super) const OLD: usize = 1;
/// All backups have the new form, and the first descriptors are of one form or the other.
pub(super) const BACKED: usize = 2;
/// The first descriptors have the new form as well.
pub(super) const NEW: usize = 3;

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
/// The checksum of the mark over all of the superblock but the checksum of that, which can be
/// the one that the superblock gets next.
fn own_sum(sb: &[u8]) -> usize {
    let mut sb = sb[..SUM].to_vec();
    put(&mut sb, 56, 0xef53);
    put32(&mut sb, MARK + 8, 0);
    crc32c(u32::MAX, &sb) as usize
}
/// Give a superblock the checksum that its features ask for.
fn seal(sb: &mut [u8]) {
    let sum = if long(sb, 100) & METADATA_SUMS == 0 {
        0
    } else {
        superblock_sum(sb)
    };
    put32(sb, SUM, sum);
}
/// A superblock with its magic number and the mark.
pub(super) fn marked(
    sb: &[u8],
    copy: &[u8],
    runs: &[Range<usize>],
    numbers: usize,
    stage: usize,
) -> Vec<u8> {
    let mut sb = sb.to_vec();
    sb[MARK..SUM].fill(0);
    sb[MARK..MARK + 8].copy_from_slice(NAME);
    let sum = copy_sum(&sb, copy);
    put32(&mut sb, MARK + 12, sum);
    put32(&mut sb, MARK + 16, numbers);
    put(&mut sb, MARK + 20, runs.len());
    put(&mut sb, MARK + 22, stage);
    for (run, place) in runs.iter().zip(sb[RUNS..].chunks_exact_mut(RUN)) {
        put32(place, 0, run.start);
        put32(place, 4, run.start >> 32);
        put32(place, 8, run.len());
    }
    let sum = own_sum(&sb);
    put32(&mut sb, MARK + 8, sum);
    seal(&mut sb);
    sb
}

/// The runs that a mark names, as many as it can have, and how many numbers its copy holds.
pub(super) fn parts(sb: &[u8]) -> (Vec<Range<usize>>, usize) {
    let count = word(sb, MARK + 20).min(MOST);
    let runs = sb[RUNS..].chunks_exact(RUN).take(count).map(|run| {
        let at = long(run, 0) | long(run, 4) << 32;
        at..at + long(run, 8)
    });
    (runs.collect(), long(sb, MARK + 16))
}

/// Where a mark leads.
pub(super) enum Lead {
    /// Nowhere: there is none, or it cannot be true.
    Nowhere,
    /// To the volume that the change was about to make.
    Copy(Loaded),
    /// The copy is damaged, and all of the old form is there with this superblock.
    Old(Vec<u8>),
    /// The copy is damaged, and the backups have the new form.
    Backups,
}
/// What to do about a change that was cut short, if there was one. Whoever made the image can
/// have written the mark, so that each part of it is looked at.
pub(super) fn pending(f: &mut File) -> Result<Lead> {
    let mut sb = read(f, 1024, 1024)?;
    if !is_marked(&sb) || own_sum(&sb) != long(&sb, MARK + 8) {
        return Ok(Lead::Nowhere);
    }
    // Only the magic number is missing of the superblock of the old form. Its checksum can be
    // that of the new one by now.
    put(&mut sb, 56, 0xef53);
    seal(&mut sb);
    Ok(match led_to(f, &sb) {
        Ok(Some(loaded)) => Lead::Copy(loaded),
        _ if word(&sb, MARK + 22) == OLD => {
            unmark(&mut sb);
            seal(&mut sb);
            Lead::Old(sb)
        }
        _ => Lead::Backups,
    })
}
fn led_to(f: &mut File, sb: &[u8]) -> Result<Option<Loaded>> {
    let (sum, count) = (long(sb, MARK + 12), word(sb, MARK + 20));
    let stage = word(sb, MARK + 22);
    let (runs, numbers) = parts(sb);
    let mut old = Disk::of(sb.to_vec(), ANY)?;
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
    let known = if switches {
        matches!(stage, OLD | BACKED | NEW)
    } else {
        stage == OLD
    };
    if form(&disk) != form(&old) || switches == (numbers > 0) || numbers > inodes || !known {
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
    if copy_sum(sb, &copy) != sum {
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
    if twice
        || moved.len() != numbers
        || !are_moved(f, &disk, &table, &moved)?
        || switches && !is_borne_out(f, (&old, &disk), &table, stage)?
    {
        return Ok(None);
    }
    Ok(Some(Loaded {
        disk,
        table,
        copy: None,
        old: false,
        switch: Some(moved),
        given_up: false,
    }))
}
/// Which groups have the first descriptors of a volume, those of a block each.
fn leaders(disk: &Disk) -> std::iter::StepBy<Range<usize>> {
    (0..disk.count).step_by(disk.size / disk.desc)
}
/// The block of descriptors that begins with that of this group.
fn part(disk: &Disk, table: &[u8], g: usize) -> Vec<u8> {
    let rest = &table[g * disk.desc..];
    let mut block = rest[..rest.len().min(disk.size)].to_vec();
    block.resize(disk.size, 0);
    block
}
/// The backups of descriptors that a group holds: where each block goes, and which one it is.
fn backups(disk: &Disk, g: usize) -> impl Iterator<Item = (usize, usize)> {
    let each = disk.size / disk.desc;
    let copies = disk.copies(g);
    let leads = g == 0 || copies.single && g % each == 0;
    let (first, count) = copies.descriptors.filter(|_| !leads).unwrap_or_default();
    let i = if copies.single { g / each } else { 0 };
    (0..count).map(move |k| (first + k, (i + k) * each))
}
/// Whether the backups hold all descriptors. A part of them that only one group has does not
/// have any.
pub(super) fn has_backups(disk: &Disk) -> bool {
    leaders(disk).all(|g| !disk.copies(g).single || g + 1 < disk.count)
        && (1..disk.count).any(|g| disk.copies(g).superblock.is_some())
}
/// Whether the new descriptors are what the disk says at this stage of the writes. Until the
/// first ones are written, those of the old form are there, and they lead to the same inodes.
/// After that, all backups have the new ones. So a mark that somebody made up takes no volume
/// from the descriptors that it has.
fn is_borne_out(
    f: &mut File,
    (old, new): (&Disk, &Disk),
    table: &[u8],
    stage: usize,
) -> Result<bool> {
    let size = new.size;
    let mut first = BTreeMap::new();
    for g in leaders(new) {
        first.insert(new.descriptor_offset(g) / size, part(new, table, g));
    }
    if stage >= BACKED {
        for g in 1..new.count {
            for (at, leader) in backups(new, g) {
                if read(f, at * size, size)? != part(new, table, leader) {
                    return Ok(false);
                }
            }
        }
    }
    if stage == NEW {
        for (&at, block) in &first {
            if read(f, at * size, size)? != *block {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    // A disk writes a sector whole or not at all.
    let unit = old.desc.max(512);
    for leader in leaders(old) {
        let at = old.descriptor_offset(leader) / size;
        let block = read(f, at * size, size)?;
        let now = first.get(&at).filter(|_| stage == BACKED);
        for (i, part) in block.chunks_exact(unit).enumerate() {
            if now.is_some_and(|now| now[i * unit..][..unit] == *part) {
                continue;
            }
            let g = leader + i * unit / old.desc;
            for (g, d) in (g..old.count).zip(part.chunks_exact(old.desc)) {
                let was = old.described(g, d);
                let is = new.described(g, &table[g * new.desc..][..new.desc]).table;
                let sound = was.expected.is_none_or(|sum| sum == was.sum)
                    && old.places(g, was.table, old.table);
                let same = old.inode_bytes() == new.inode_bytes();
                if !sound
                    || same && was.table != is
                    || !same && !are_copied(f, (old, was.table), (new, is))?
                {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}
/// Whether all inodes of a group that live in one of two tables are the same in both.
fn are_copied(f: &mut File, old: (&Disk, usize), new: (&Disk, usize)) -> Result<bool> {
    let ((old, was), (new, is)) = (old, new);
    let (from, to) = (old.inode_bytes(), new.inode_bytes());
    // All but the checksum, the upper half of which is not in the first 128 bytes.
    let what = |inode: &[u8]| {
        let mut inode = inode[..from].to_vec();
        inode[0x7c..0x7e].fill(0);
        if let Some(half) = inode.get_mut(0x82..0x84) {
            half.fill(0);
        }
        inode
    };
    let step = STEP / to;
    for i in (0..old.ipg).step_by(step) {
        let count = step.min(old.ipg - i);
        let olds = read(f, was * old.size + i * from, count * from)?;
        let news = read(f, is * new.size + i * to, count * to)?;
        let mut pairs = olds.chunks_exact(from).zip(news.chunks_exact(to));
        if pairs.any(|(old, new)| (lives(old) || lives(new)) && what(old) != what(new)) {
            return Ok(false);
        }
    }
    Ok(true)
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
        let mut sb = marked(&sb, &copy, runs, moved.len(), OLD);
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
            let stage = word(&read(self.f, 1024, 1024)?, MARK + 22);
            if stage < BACKED {
                self.write_backups()?;
            }
            if stage < NEW {
                self.write_leaders()?;
            }
        }
        self.write_superblock()?;
        settle(self.f)?;
        self.reload()?;
        (self.tally.modified, self.tally.repaired) = (true, true);
        Ok(())
    }
    /// Give all backups the new form. While a group has the descriptors of one form and the
    /// superblock of the other, that has no magic number, so that nobody goes by it. One half
    /// of the backups is whole at each moment, unless the groups have parts of one.
    pub(super) fn write_backups(&mut self) -> Result<()> {
        let holders = |v: &Self, g: usize| {
            v.disk.copies(g).superblock.is_some() || backups(&v.disk, g).next().is_some()
        };
        let all: Vec<_> = (1..self.count()).filter(|&g| holders(self, g)).collect();
        let half = if self.disk.incompat() & META_BG == 0 {
            all.len().div_ceil(2)
        } else {
            all.len()
        };
        for groups in all.chunks(half.max(1)) {
            let supers: Vec<_> = groups
                .iter()
                .filter_map(|&g| self.copy_of_superblock(g))
                .collect();
            let hidden = supers.iter().map(|(at, block)| {
                let mut block = block.clone();
                put(&mut block, 56, 0);
                (*at, block)
            });
            self.write_blocks(hidden.collect())?;
            for &g in groups {
                let blocks: Vec<_> = backups(&self.disk, g)
                    .map(|(at, leader)| (at, part(&self.disk, &self.table, leader)))
                    .collect();
                self.write_blocks(blocks)?;
            }
            self.write_blocks(supers)?;
        }
        self.reach(BACKED)
    }
    /// Write the first descriptors of all groups.
    pub(super) fn write_leaders(&mut self) -> Result<()> {
        let blocks = leaders(&self.disk).map(|g| {
            let at = self.disk.descriptor_offset(g) / self.disk.size;
            (at, part(&self.disk, &self.table, g))
        });
        self.write_blocks(blocks.collect())?;
        self.reach(NEW)
    }
    /// Note in the mark how far the writes are.
    fn reach(&mut self, stage: usize) -> Result<()> {
        let mut sb = read(self.f, 1024, 1024)?;
        put(&mut sb, MARK + 22, stage);
        let sum = own_sum(&sb);
        put32(&mut sb, MARK + 8, sum);
        self.write_first(&sb)
    }
    fn write_first(&mut self, sb: &[u8]) -> Result<()> {
        let at = 1024 / self.disk.size;
        self.keep([at..at + 1])?;
        write(self.f, 1024, sb)?;
        settle(self.f)
    }
    /// Write the superblock over one with a mark. It has two sectors, and a cut can come
    /// between them. So the second one comes first, with the mark and with the checksum of the
    /// new superblock with it. Then the first one brings the magic number back, which has the
    /// mark not count any more, and the last write takes it out.
    pub(super) fn replace_marked(&mut self, now: &[u8]) -> Result<()> {
        let next = self.disk.sb.clone();
        let mut sb = now.to_vec();
        if own_sum(now) != long(now, MARK + 8) {
            // It never counted.
            sb[512..].copy_from_slice(&next[512..]);
            return self.write_first(&sb);
        }
        sb[512..MARK].copy_from_slice(&next[512..MARK]);
        let sum = own_sum(&sb);
        put32(&mut sb, MARK + 8, sum);
        let mut both = next;
        both[MARK..SUM].copy_from_slice(&sb[MARK..SUM]);
        seal(&mut both);
        sb[SUM..].copy_from_slice(&both[SUM..]);
        self.write_first(&sb)?;
        self.write_first(&both)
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
