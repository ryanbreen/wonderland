//! Transactions that a person writes to the journal, as debugfs does it to try how they are
//! replayed. See "Journal (jbd2)" in the kernel.org ext4 documentation.
use super::super::edit::{refuse, Editor};
use super::*;

/// A log that is being written to.
pub(in crate::admin) struct Pen {
    log: Log,
    /// Where the next transaction goes, its number, and how many blocks there are for it.
    at: usize,
    next: usize,
    left: usize,
    /// The log is still empty.
    fresh: bool,
}
impl Pen {
    /// How many blocks the log has room for.
    pub fn room(&self) -> usize {
        self.left
    }
}
impl Log {
    /// Have the superblock of the journal be one that can name features.
    fn modern(&mut self) {
        if high(&self.head, 4) != 4 {
            self.head[0x24..].fill(0);
            put_high(&mut self.head, 4, 4);
            put_high(&mut self.head, 0x40, 1);
        }
    }
    /// Turn features on and off, by the word that has them.
    fn turn(&mut self, at: usize, on: usize, off: usize) {
        self.modern();
        let bits = high(&self.head, at) & !off | on;
        put_high(&mut self.head, at, bits);
        *self = Self::new(
            std::mem::take(&mut self.head),
            std::mem::take(&mut self.places),
        );
    }
    /// The blocks of a transaction that say which older copies count no more.
    pub(super) fn revoking(&self, number: usize, blocks: &[usize]) -> Vec<Vec<u8>> {
        let size = self.head.len();
        let each = if self.wide { 8 } else { 4 };
        let tail = if self.sums == 0 { 0 } else { 4 };
        let pages = blocks.chunks((size - tail - 16) / each).map(|part| {
            let mut page = vec![0; size];
            let len = 16 + each * part.len();
            for (at, value) in [(0, MAGIC), (4, REVOKE), (8, number), (12, len)] {
                put_high(&mut page, at, value);
            }
            for (block, place) in part.iter().zip((16..).step_by(each)) {
                if self.wide {
                    put_high(&mut page, place, block >> 32);
                }
                put_high(&mut page, place + each - 4, block & 0xffff_ffff);
            }
            if tail > 0 {
                let sum = self.sum(&page, size - 4);
                put_high(&mut page, size - 4, sum);
            }
            page
        });
        pages.collect()
    }
}
impl Editor<'_> {
    /// Make the journal ready for transactions. They go behind those that it has. `sums` asks
    /// for checksums, of a version where the volume has checksums of its own. The answer says
    /// also whether they were left out, as the log has something already.
    pub fn open_log(&mut self, sums: Option<usize>, apart: Option<PathBuf>) -> Result<(Pen, bool)> {
        self.may_write_log()?;
        let v = &mut self.v;
        let damaged = || Error::other("the journal is damaged: run e2fsck first");
        let (head, places) = if v.has_journal_apart() {
            if v.log.is_some() {
                return refuse("an undo file cannot hold what a journal on another device had");
            }
            v.journal_path = apart.or(v.journal_path.take());
            v.journal_apart()
                .map_err(|_| Error::other("the journal of this volume was not found"))?
        } else {
            let n = long(&v.disk.sb, 0xe0);
            let (_, places) = v.journal_places(n).ok_or_else(damaged)?;
            (v.log_blocks(places[0], 1)?, places)
        };
        let mut log = Log::new(head, places);
        if high(&log.head, 0) != MAGIC || !log.is_sound(v.disk.size) || log.unknown().is_some() {
            return Err(damaged());
        }
        let start = high(&log.head, 28);
        if start != 0 && log.fast > 0 {
            return refuse(
                "the journal can hold fast commits, which would be lost: run e2fsck first",
            );
        }
        let found = v.read_log(&log, start)?;
        if found.damage.is_some() {
            return Err(damaged());
        }
        let late = sums.is_some() && start != 0;
        if start == 0 {
            if v.disk.incompat() & WIDE != 0 {
                log.turn(0x28, WIDE_NUMBERS, 0);
            }
            match sums {
                Some(2) if v.disk.has_sums() => log.turn(0x28, SUMS_2, SUMS_3),
                Some(_) if v.disk.has_sums() => log.turn(0x28, SUMS_3, SUMS_2),
                Some(_) => log.turn(0x24, SUMS, 0),
                None => {}
            }
            if log.sums != 0 {
                log.turn(0x24, 0, SUMS);
            }
        }
        let (at, left) = found.room;
        v.is_ours()?;
        if start == 0 {
            v.point(&mut log, found.next, 0)?;
        }
        let pen = Pen {
            log,
            at,
            next: found.next,
            left,
            fresh: start == 0,
        };
        Ok((pen, late))
    }
    /// Write a transaction. Without `commit`, it has no end, and a replay leaves it out.
    pub fn log_transaction(
        &mut self,
        pen: &mut Pen,
        blocks: &[(usize, Vec<u8>)],
        revoked: &[usize],
        commit: bool,
    ) -> Result<()> {
        self.may_write_log()?;
        let v = &mut self.v;
        let numbers = blocks.iter().map(|(n, _)| n).chain(revoked);
        // What comes before the superblock is not a part of the volume.
        let own = usize::from(v.disk.size == 1024)..v.disk.blocks;
        if numbers.into_iter().any(|n| !own.contains(n)) {
            return refuse("Illegal block number while writing journal\n");
        }
        if !revoked.is_empty() && pen.log.incompat() & REVOKES == 0 {
            pen.log.turn(0x28, REVOKES, 0);
            pen.log.sign();
            v.write_log(pen.log.places[0], &pen.log.head)?;
        }
        let time = now()?;
        let mut pages = pen.log.pages(pen.next, blocks, revoked, time)?;
        if !commit {
            pages.pop();
        }
        if pages.len() > pen.left {
            return refuse("No space left on device while writing journal\n");
        }
        v.is_ours()?;
        if std::mem::take(&mut pen.fresh) {
            v.point(&mut pen.log, pen.next, pen.at)?;
            let incompat = v.disk.incompat() | NEEDS_RECOVERY;
            put32(&mut v.disk.sb, 96, incompat);
        }
        for (i, page) in pages.iter().enumerate() {
            if commit && i + 1 == pages.len() {
                v.settle_log()?;
            }
            let place = pen.log.places[pen.log.after(pen.at, i)];
            v.write_log(place, page)?;
        }
        v.settle_log()?;
        pen.at = pen.log.after(pen.at, pages.len());
        pen.left -= pages.len();
        pen.next = (pen.next + 1) & 0xffff_ffff;
        Ok(())
    }
}
