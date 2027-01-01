//! What the volume keeps for itself in inodes, and what is made again when it is
//! damaged: the journal, and the room for the table of the groups to grow. From
//! the kernel.org ext4 documentation.
use super::super::files::{attribute_block, length, mode, Use};
use super::super::layout::*;
use super::super::*;
use super::maps::seek;
use super::mend::Part;
use super::volume::Volume;
use super::{Mode, NewJournal, Problem};
use crate::make::{journal_blocks, orphan_blocks};
use std::ops::Range;

const ROOM: usize = 7;
const JOURNAL_INODE: usize = 8;

impl Volume<'_> {
    /// A new inode without blocks.
    pub fn new_inode(&self, mode: usize, links: usize, bytes: usize) -> Vec<u8> {
        let len = self.disk.inode_bytes();
        let mut inode = vec![0; len];
        put(&mut inode, 0, mode);
        put(&mut inode, 26, links);
        put32(&mut inode, 4, bytes & 0xffff_ffff);
        put32(&mut inode, 108, bytes >> 32);
        for at in [8, 12, 16] {
            put32(&mut inode, at, self.time);
        }
        if len >= 160 {
            // The fields past the first 128 bytes, and the time of creation.
            put(&mut inode, 128, 32);
            put32(&mut inode, 144, self.time);
        }
        if self.disk.incompat() & EXTENTS != 0 {
            put32(&mut inode, 32, 0x8_0000);
            put(&mut inode, 40, 0xf30a);
            put(&mut inode, 44, 4);
        }
        inode
    }

    /// Make the inode again that holds the room for the group table to grow: one
    /// block that lists the blocks after the table, each of which lists its copies
    /// in other groups.
    pub fn make_room_inode(&mut self) -> Result<()> {
        self.near = self.disk.first;
        let at = self.fresh(1)?.start;
        let inode = self.new_inode(0o100600, 1, 0);
        self.redo = true;
        self.list_room(at, inode)
    }
    /// Write that inode, with the list in a block that is free.
    pub fn list_room(&mut self, at: usize, mut inode: Vec<u8>) -> Result<()> {
        let size = self.disk.size;
        let per = size / 4;
        let reserved = word(&self.disk.sb, 206);
        let start = self.places_of_room()[0];
        let copies = self.copies_of_room();
        let mut double = vec![0; size];
        for i in 0..reserved {
            let first = start + i;
            put32(&mut double, (first - 1024 / size - 1) % per * 4, first);
            let mut list = vec![0; size];
            for (k, copy) in copies.iter().take(per).enumerate() {
                put32(&mut list, k * 4, first + copy);
            }
            self.stage(first, list);
        }
        self.stage(at, double);
        let bytes = (12 + per + per * per) * size;
        put32(&mut inode, 4, bytes & 0xffff_ffff);
        put32(&mut inode, 108, bytes >> 32);
        put32(&mut inode, 32, 0);
        inode[40..100].fill(0);
        put32(&mut inode, 40 + 13 * 4, at);
        self.hold(
            &mut inode,
            self.needed(0, 1 + reserved * (1 + copies.len())),
        );
        self.stage_inode(ROOM, inode)
    }
    /// How many blocks after those of the first group the inode has the copies of that
    /// room, in each other group with one.
    pub fn copies_of_room(&self) -> Vec<usize> {
        (1..self.count())
            .filter(|&g| {
                let copies = self.disk.copies(g);
                copies.descriptors.is_some() && !copies.single
            })
            .map(|g| g * self.disk.per)
            .collect()
    }
    /// Where the room for the group table to grow begins, in the first group and
    /// in each with a copy.
    pub fn places_of_room(&self) -> Vec<usize> {
        (0..self.count())
            .map(|g| self.disk.copies(g))
            .filter_map(|copies| copies.descriptors.filter(|_| !copies.single))
            .map(|(first, count)| first + count)
            .collect()
    }

    /// Look for the journal where the superblock does not say that it is: in the
    /// inode that is kept for it, or in the copy of its places in the superblock.
    pub fn find_journal(&mut self, n: usize) -> Result<Option<(Vec<u8>, Vec<usize>)>> {
        let said = self.disk.compat() & JOURNAL != 0;
        let needed = self.disk.incompat() & NEEDS_RECOVERY != 0;
        if !said && !needed || self.inodes() < JOURNAL_INODE {
            return Ok(None);
        }
        if n != JOURNAL_INODE {
            let Some(found) = self.journal_in(JOURNAL_INODE)? else {
                return Ok(None);
            };
            put32(&mut self.disk.sb, 0xe0, JOURNAL_INODE);
            self.told("The journal is in the inode that is kept for it.")?;
            (self.tally.modified, self.tally.repaired) = (!self.looks(), !self.looks());
            return Ok(Some(found));
        }
        let sb = &self.disk.sb;
        if sb[0xfd] != 1 || sb[0x10c..0x148].iter().all(|&b| b == 0) {
            return Ok(None);
        }
        let bytes = long(sb, 0x14c) | long(sb, 0x148) << 32;
        let places = sb[0x10c..0x148].to_vec();
        let mut inode = self.new_inode(0o100600, 1, bytes);
        inode[40..100].copy_from_slice(&places);
        let flags = if word(&places, 0) == 0xf30a {
            0x8_0000
        } else {
            0
        };
        put32(&mut inode, 32, flags);
        let now = self.inode(n)?;
        // Only this one keeps the number that its checksums count with.
        inode[100..104].copy_from_slice(&now[100..104]);
        let count = self.disk.map(self.f, n, &inode).unwrap_or_default();
        let count = self.taken_by(count.iter().map(|run| Part {
            first: match run.place {
                Use::Data(first) => Some(first),
                _ => None,
            },
            block: run.block,
            count: run.count,
            unwritten: run.unwritten,
            leads: None,
        }));
        self.hold(&mut inode, count);
        let before = self.disk.staged.clone();
        self.stage_inode(n, inode)?;
        let found = self.journal_in(n)?;
        if let Some((inode, _)) = &found {
            self.journal_inode = Some(inode.clone());
            self.told("The journal is where its places in the superblock lead to.")?;
            (self.tally.modified, self.tally.repaired) = (!self.looks(), !self.looks());
        } else {
            self.disk.staged = before;
        }
        Ok(found)
    }
    pub fn journal_in(&mut self, n: usize) -> Result<Option<(Vec<u8>, Vec<usize>)>> {
        let Some((inode, places)) = self.journal_places(n) else {
            return Ok(None);
        };
        let head = self.block(places[0])?;
        Ok((head[..4] == [0xc0, 0x3b, 0x39, 0x98]).then_some((inode, places)))
    }
    /// Take the journal out of the superblock. The answer says whether that was
    /// agreed on.
    pub fn drop_journal(&mut self, n: usize, there: bool) -> Result<bool> {
        let text = format!("Superblock has an invalid journal (inode {n}).");
        let problem = Problem::new(text).line().clear();
        // The changes that the journal may hold would go with it. A copy of the
        // superblock is too old to tell whether there are some.
        let held = self.disk.incompat() & NEEDS_RECOVERY != 0 || self.copy.is_some();
        if !self.must(if held { problem.stop() } else { problem })? {
            if there && self.looks() {
                self.ask(Problem::new("Journal superblock is corrupt.").line())?;
            }
            return Ok(false);
        }
        if n != 0 && self.disk.compat() & JOURNAL != 0 {
            self.say("*** journal has been deleted ***\n")?;
        }
        let (compat, incompat) = (self.disk.compat(), self.disk.incompat());
        put32(&mut self.disk.sb, 92, compat & !JOURNAL);
        put32(&mut self.disk.sb, 96, incompat & !NEEDS_RECOVERY);
        self.forget_journal(!there);
        self.remake_journal = true;
        Ok(true)
    }
    pub fn forget_journal(&mut self, number: bool) {
        let sb = &mut self.disk.sb;
        if number {
            put32(sb, 0xe0, 0);
        }
        sb[0xfd] = 0;
        sb[0x10c..0x150].fill(0);
    }
    /// Make a new journal in the place of the one that was taken away, once it is
    /// known which blocks are free.
    pub fn new_journal(&mut self) -> Result<()> {
        let Some(count) = journal_blocks(self.disk.blocks).filter(|_| self.remake_journal) else {
            return Ok(());
        };
        let problem = Problem::new("").after("");
        let problem = if self.mode == Mode::Preen {
            Problem {
                text: "Recreate journal".into(),
                ..problem.verb("", "")
            }
        } else {
            problem.verb("Recreate journal", "")
        };
        if !self.ask(problem)? {
            return self.drop_orphan_file();
        }
        // Some more lead to them.
        if self.room() < self.needed(count, count / 64 + 8) {
            self.say(&format!(
                "There is no room for a journal of {count} blocks, and the volume has none."
            ))?;
            return self.drop_orphan_file();
        }
        self.make_journal(NewJournal {
            count,
            fast: 0,
            from: None,
        })?;
        self.say(&format!(
            "Creating journal ({count} blocks):  Done.\n\n*** journal has been regenerated ***"
        ))
    }
    /// Give the volume a journal of so many blocks, which are free.
    pub fn make_journal(&mut self, journal: NewJournal) -> Result<()> {
        let NewJournal { count, fast, from } = journal;
        let data = match from {
            Some(at) => self.following(at, count)?,
            None => self.largest(count)?,
        };
        let blank = data.iter().map(|part| part.block..part.block + part.count);
        self.blank.extend(blank);
        let size = self.disk.size;
        let mut head = vec![0; size];
        let numbers = [0xc03b_3998, 4, 0, size, count, 1, 1, 0];
        for (i, number) in numbers.into_iter().enumerate() {
            head[i * 4..i * 4 + 4].copy_from_slice(&(number as u32).to_be_bytes());
        }
        head[0x30..0x40].copy_from_slice(&self.disk.sb[104..120]);
        head[0x43] = 1;
        head[0x54..0x58].copy_from_slice(&(fast as u32).to_be_bytes());
        self.stage(data[0].block, head);
        let inode = self.new_inode(0o100600, 1, count * size);
        let sb = &mut self.disk.sb;
        let compat = long(sb, 92) | JOURNAL;
        put32(sb, 92, compat);
        put32(sb, 0xe0, JOURNAL_INODE);
        // The kernel does not mount a volume that names a device for it too.
        put32(sb, 0xe4, 0);
        sb[0xfd] = 1;
        put32(sb, 0x148, count * size >> 32);
        put32(sb, 0x14c, count * size & 0xffff_ffff);
        self.stage_inode(JOURNAL_INODE, inode)?;
        self.remake(JOURNAL_INODE, &data, Vec::new(), true)
            .map(|_| ())
    }
    /// Take the next free blocks for a file from one on, and go on from the start after the end.
    fn following(&mut self, from: usize, count: usize) -> Result<Vec<Part>> {
        let mut parts = Vec::new();
        let mut first = 0;
        self.near = from;
        while first < count {
            let found = self.fresh(count - first)?;
            parts.push(Part {
                first: Some(first),
                block: found.start,
                count: found.len(),
                unwritten: false,
                leads: None,
            });
            first += found.len();
        }
        Ok(parts)
    }
    /// Take free blocks for a file, in as few pieces as there can be.
    pub fn largest(&mut self, count: usize) -> Result<Vec<Part>> {
        let mut free = Vec::new();
        for g in 0..self.count() {
            let (span, ratio) = (self.disk.span(g), self.disk.ratio);
            let map = self.blocks.map(g, self.disk.size);
            // The last cluster of all has to be whole.
            let (mut at, end) = (0, span.len() / ratio);
            while at < end {
                let start = seek(&map, at, end, false);
                at = seek(&map, start, end, true);
                if start < at {
                    free.push(span.start + start * ratio..span.start + at * ratio);
                }
            }
        }
        free.sort_by_key(|range| std::cmp::Reverse(range.len()));
        let mut left = count;
        let mut taken = Vec::new();
        for range in free {
            let some = range.start..range.start + left.min(range.len());
            left -= some.len();
            self.blocks.claim(some.start, some.len(), |_| {});
            self.taken.claim(some.start, some.len(), |_| {});
            self.enter(some.clone(), true)?;
            taken.push(some);
            if left == 0 {
                break;
            }
        }
        taken.sort_unstable_by_key(|range| range.start);
        let mut first = 0;
        let parts = taken.into_iter().map(|range: Range<usize>| {
            let part = Part {
                first: Some(first),
                block: range.start,
                count: range.len(),
                unwritten: false,
                leads: None,
            };
            first += part.count;
            part
        });
        Ok(parts.collect())
    }
    /// Make the file that lists orphans again when it lacks a block, with as many
    /// as mke2fs(8) gives it. The kernel does not mount a volume without them.
    pub fn whole_orphan_file(&mut self, n: usize) -> Result<()> {
        let inode = self.inode(n)?;
        let runs = self.disk.map(self.f, n, &inode)?;
        let mut hole = 0;
        for run in &runs {
            match run.place {
                Use::Data(first) if first == hole => hole += run.count,
                _ => {}
            }
        }
        if hole > 0 && hole * self.disk.size >= long(&inode, 4) {
            return Ok(());
        }
        self.told(&format!(
            "Orphan file (inode {n}) contains hole at block {hole}."
        ))?;
        let problem = Problem::new("Failed to initialize orphan file.");
        let problem = problem.line().verb("Recreate", "WILL RECREATE");
        if self.tally.hidden && !self.looks() {
            // Which blocks are free is not known.
            return self.leave(problem);
        }
        if !self.ask(problem)? {
            return Ok(());
        }
        let count = orphan_blocks(self.disk.blocks);
        for run in runs {
            for at in run.block..run.block + run.count {
                self.release(at)?;
            }
        }
        if self.room() < self.needed(count, 8) {
            self.say(&format!(
                "There is no room for a list of orphans of {count} blocks, and the volume has none."
            ))?;
            self.no_orphan_file();
            self.free_inode(n, false)?;
            return self.edit_inode(n, |inode| inode.fill(0));
        }
        self.fill_orphan_file(n, count)?;
        self.say(&format!("Creating orphan file ({count} blocks):  Done."))
    }
    /// Give the inode of the file that lists orphans so many empty blocks.
    pub fn fill_orphan_file(&mut self, n: usize, count: usize) -> Result<()> {
        let mut inode = self.inode(n)?;
        let data = self.largest(count)?;
        let bytes = count * self.disk.size;
        put32(&mut inode, 4, bytes & 0xffff_ffff);
        put32(&mut inode, 108, bytes >> 32);
        self.stage_inode(n, inode.clone())?;
        self.remake(n, &data, Vec::new(), true)?;
        for part in data {
            for at in part.block..part.block + part.count {
                self.empty_list(n, &inode, at);
            }
        }
        Ok(())
    }

    /// The superblock names an inode for the file that lists orphans that can be one.
    pub fn names_orphan_file(&mut self) -> Result<()> {
        if self.disk.compat() & ORPHAN_FILE == 0 || self.orphan_file().is_some() {
            return Ok(());
        }
        let problem = match self.disk.compat() & JOURNAL {
            0 => Problem::new("Superblock has orphan file without journal.").line(),
            _ => {
                let n = long(&self.disk.sb, 0x280);
                Problem::new(format!("Orphan file inode {n} is not regular file."))
            }
        };
        if self.ask(problem.clear())? {
            self.no_orphan_file();
        }
        Ok(())
    }
    /// Whether the volume can have the file that lists orphans which it names. A
    /// file of something else that takes its place would be lost, and without a
    /// journal there is none.
    pub fn check_orphan_file(&mut self) -> Result<()> {
        let Some(n) = self.orphan_file() else {
            return Ok(());
        };
        if self.disk.compat() & JOURNAL == 0 && !self.remake_journal {
            let text = "Superblock has orphan file without journal.";
            if self.ask(Problem::new(text).line().clear())? {
                self.no_orphan_file();
                if self.names()?[n] == 0 && !self.looks() {
                    self.edit_inode(n, |inode| inode.fill(0))?;
                }
            }
            return Ok(());
        }
        let mut inode = self.inode(n)?;
        if word(&inode, 26) == 0 {
            return Ok(());
        }
        if self.orphan_file_fits()? {
            // It has no holes, and is as long as its blocks.
            let runs = self.disk.map(self.f, n, &inode)?;
            let count: usize = runs
                .iter()
                .filter(|run| matches!(run.place, Use::Data(_)))
                .map(|run| run.count)
                .sum();
            let (said, right) = (length(&inode), count * self.disk.size);
            let whole = runs.iter().all(|run| match run.place {
                Use::Data(first) => first + run.count <= count,
                _ => true,
            });
            if said != right && whole {
                let text = format!("Inode {n}, i_size is {said}, should be {right}.");
                if self.ask(Problem::new(text))? {
                    put32(&mut inode, 4, right & 0xffff_ffff);
                    put32(&mut inode, 108, right >> 32);
                    self.stage_inode(n, inode)?;
                }
            }
            return Ok(());
        }
        if self.names()?[n] != 0 {
            let text = format!("Orphan file (inode {n}) does not list orphans.");
            if self.ask(Problem::new(text).line().clear())? {
                self.no_orphan_file();
            }
        } else if mode(&inode) >> 12 != 8 {
            let text = format!("Orphan file inode {n} is not regular file.");
            if self.ask(Problem::new(text).clear())? {
                put(&mut inode, 0, 0o100600);
                self.stage_inode(n, inode)?;
            }
        }
        Ok(())
    }
    /// Take the mark of the file that lists orphans out of the superblock.
    pub fn no_orphan_file(&mut self) {
        let features = self.disk.compat() & !ORPHAN_FILE;
        put32(&mut self.disk.sb, 92, features);
        put32(&mut self.disk.sb, 0x280, 0);
        let features = self.disk.restrict() & !ORPHANS;
        put32(&mut self.disk.sb, 100, features);
    }
    /// Remove the file that lists orphans, which only a journal has a use for.
    fn drop_orphan_file(&mut self) -> Result<()> {
        let Some(n) = self.orphan_file().filter(|_| !self.looks()) else {
            return Ok(());
        };
        let inode = self.inode(n)?;
        let mut blocks = Vec::new();
        for run in self.disk.map(self.f, n, &inode)? {
            if !matches!(run.place, Use::Data(_)) || attribute_block(&inode) != 0 {
                return Ok(());
            }
            blocks.extend(run.block..run.block + run.count);
        }
        if self.free_blocks(&mut blocks)? && self.free_inode(n, false)? {
            self.no_orphan_file();
            let time = self.time;
            self.edit_inode(n, |inode| {
                put(inode, 26, 0);
                put32(inode, 20, time);
            })?;
        }
        Ok(())
    }
}
