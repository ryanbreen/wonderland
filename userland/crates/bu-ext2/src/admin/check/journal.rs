//! What the journal of ext3 and ext4 holds is written to its place before
//! anything else is looked at, by "Journal (jbd2)" in the kernel.org ext4
//! documentation. Only whole transactions count. A block that is damaged, or
//! listed by one that is, stays in the journal, and the volume is checked then.
use super::super::files::{mode, Use};
use super::super::layout::*;
use super::super::*;
use super::volume::Volume;
use super::{Event, Halt, Problem};
use crate::crc::{crc32_be, crc32c};
use std::collections::BTreeMap;

const MAGIC: usize = 0xc03b_3998;
const DESCRIPTOR: usize = 1;
const COMMIT: usize = 2;
const REVOKE: usize = 5;

/// The checksums that only transactions as a whole have.
const SUMS: usize = 1;
const REVOKES: usize = 1;
const WIDE_NUMBERS: usize = 2;
const LATE_COMMITS: usize = 4;
const SUMS_2: usize = 8;
const SUMS_3: usize = 16;

const ESCAPED: usize = 1;
const SAME_UUID: usize = 2;
const LAST: usize = 8;

/// A number of the journal, which begins with its highest byte.
fn high(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}
fn put_high(b: &mut [u8], at: usize, value: usize) {
    b[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
}

/// What is wrong with the log.
enum Damage {
    /// The commit block of this transaction, which ends the replay.
    Commit(usize),
    /// Another block, whose checksum is wrong.
    Sum,
    /// What a block says cannot be true.
    Sense,
}
/// The copy of a block that the last transaction with it holds.
struct Copy {
    /// Its place in the log.
    at: usize,
    sequence: usize,
    escaped: bool,
}
struct Log {
    /// Where each block of the journal lies.
    places: Vec<usize>,
    head: Vec<u8>,
    first: usize,
    end: usize,
    /// The checksums of version 2, or of version 3.
    sums: usize,
    wide: bool,
    seed: u32,
}
impl Log {
    fn incompat(&self) -> usize {
        if high(&self.head, 4) == 3 {
            0
        } else {
            high(&self.head, 0x28)
        }
    }
    /// The checksum of a block of the journal, whose own field counts as zero.
    fn sum(&self, block: &[u8], at: usize) -> usize {
        let state = crc32c(crc32c(self.seed, &block[..at]), &[0; 4]);
        crc32c(state, &block[at + 4..]) as usize
    }
    fn tail_fits(&self, block: &[u8]) -> bool {
        let at = block.len() - 4;
        self.sums == 0 || self.sum(block, at) == high(block, at)
    }
    /// The block of the log after some others, which goes on from its start.
    fn after(&self, at: usize, count: usize) -> usize {
        self.first + (at - self.first + count) % (self.end - self.first)
    }
    /// What a descriptor block lists: a block of the volume, the flags, and the
    /// checksum of the data.
    fn tags(&self, block: &[u8]) -> Option<Vec<(usize, usize, usize)>> {
        let end = block.len() - if self.sums == 0 { 0 } else { 4 };
        let short = if self.sums == 3 {
            16
        } else {
            8 + if self.wide { 4 } else { 0 }
        };
        let (mut at, mut tags) = (12, Vec::new());
        loop {
            let tag = block[..end].get(at..at + short)?;
            let (flags, sum, upper) = if self.sums == 3 {
                (high(tag, 4), high(tag, 12), high(tag, 8))
            } else {
                let half = |at: usize| usize::from(tag[at]) << 8 | usize::from(tag[at + 1]);
                (half(6), half(4), if self.wide { high(tag, 8) } else { 0 })
            };
            let upper = if self.wide { upper } else { 0 };
            tags.push((high(tag, 0) | upper << 32, flags, sum));
            at += short + if flags & SAME_UUID == 0 { 16 } else { 0 };
            if flags & LAST != 0 {
                return Some(tags);
            }
        }
    }
    /// The blocks whose older copies in the log no longer count.
    /// Without a length that can be true, all that the block has counts: a copy
    /// that is written by mistake can destroy a file. The answer says whether the
    /// length was true.
    fn revoked(&self, block: &[u8]) -> (Vec<usize>, bool) {
        let each = if self.wide { 8 } else { 4 };
        let end = block.len() - if self.sums == 0 { 0 } else { 4 };
        let count = high(block, 12);
        let true_count = (16..=end).contains(&count) && (count - 16).is_multiple_of(each);
        let numbers = block[16..if true_count { count } else { end }].chunks_exact(each);
        let numbers = numbers.map(|n| {
            if self.wide {
                high(n, 0) << 32 | high(n, 4)
            } else {
                high(n, 0)
            }
        });
        (numbers.collect(), true_count)
    }
}
/// What the log holds.
struct Found {
    copies: BTreeMap<usize, Copy>,
    /// The number of the first transaction that is not replayed.
    next: usize,
    damage: Option<Damage>,
    /// Where copies belong that are not what was logged.
    spoiled: Vec<usize>,
}

impl Volume<'_> {
    /// The words of the original for a journal that cannot be used, where it
    /// stops as well.
    fn no_journal(&mut self) -> Error {
        self.tally.errors = true;
        Error::other(Halt::Journal)
    }
    /// The inode of the journal and where its blocks lie, unless it is damaged.
    fn journal_places(&mut self, n: usize) -> Option<(Vec<u8>, Vec<usize>)> {
        if n == 0 || n > self.inodes() {
            return None;
        }
        let inode = self.inode(n).ok()?;
        self.disk.check_inode(n, &inode).ok()?;
        if mode(&inode) >> 12 != 8 || word(&inode, 26) == 0 {
            return None;
        }
        let mut places = Vec::new();
        for run in self.disk.map(self.f, n, &inode).ok()? {
            if let Use::Data(first) = run.place {
                if first != places.len() || run.unwritten {
                    return None;
                }
                places.extend(run.block..run.block + run.count);
            }
        }
        // mke2fs(8): a journal has at least 1024 blocks. The upper half of its size
        // is looked at with the other inodes.
        (places.len() >= 1024 && long(&inode, 4) == places.len() * self.disk.size)
            .then_some((inode, places))
    }
    /// Check the journal, and write what it holds to its place. The answer says
    /// whether the volume needs a check for it.
    pub fn journal(&mut self) -> Result<bool> {
        // A journal on a device of its own is named by its UUID.
        if self.disk.sb[0xd0..0xe0] != [0; 16] {
            self.told("Can't find external journal")?;
            self.tally.errors = true;
            return Err(Error::other(Halt::Elsewhere));
        }
        let needed = self.disk.incompat() & NEEDS_RECOVERY != 0;
        let named = self.disk.compat() & JOURNAL != 0;
        if needed && !named {
            return Err(Error::other(
                "the superblock asks for the replay of a journal, and says that there is none; nothing was changed",
            ));
        }
        let n = long(&self.disk.sb, 0xe0);
        if n == 0 && !named {
            return Ok(false);
        }
        let mut found = self.journal_places(n);
        let mut head = Vec::new();
        if let Some((_, places)) = &found {
            head = self.disk.block(self.f, places[0])?;
            if high(&head, 0) != MAGIC {
                found = None;
            }
        }
        let Some((inode, places)) = found else {
            let text = format!("Superblock has an invalid journal (inode {n}).");
            self.hide(Problem::new(text).line().clear())?;
            return Err(self.no_journal());
        };
        if !named {
            return Ok(false);
        }
        let version = high(&head, 4);
        let (end, first, start) = (high(&head, 16), high(&head, 20), high(&head, 28));
        let mut log = Log {
            places,
            first,
            end,
            sums: 0,
            wide: false,
            seed: 0,
            head,
        };
        let incompat = log.incompat();
        let sums = incompat & (SUMS_2 | SUMS_3);
        log.sums = match sums {
            0 => 0,
            SUMS_2 => 2,
            _ => 3,
        };
        log.wide = incompat & WIDE_NUMBERS != 0;
        log.seed = crc32c(u32::MAX, &log.head[0x30..0x40]);
        for (at, known, what) in [
            (
                0x28,
                REVOKES | WIDE_NUMBERS | LATE_COMMITS | SUMS_2 | SUMS_3,
                "incompatible",
            ),
            (0x2c, 0, "read-only"),
        ] {
            if version == 4 && high(&log.head, at) & !known != 0 {
                let text = format!("Journal superblock has an unknown {what} feature flag set.");
                self.hide(Problem::new(text).line().abort())?;
                return Err(self.no_journal());
            }
        }
        let mut whole = log.head[..1024].to_vec();
        whole[0xfc..0x100].fill(0);
        let sound = matches!(version, 3 | 4)
            && high(&log.head, 12) == self.disk.size
            && (first + 2..=log.places.len()).contains(&end)
            && first > 0
            && (start == 0 || (first..end).contains(&start))
            && sums != SUMS_2 | SUMS_3
            && (sums == 0
                || log.head[0x50] == 4
                    && crc32c(u32::MAX, &whole) as usize == high(&log.head, 0xfc));
        if !sound {
            // The original empties such a journal, and with it what was not yet
            // written to its place. That goes only with an answer.
            let problem = Problem::new("Journal superblock is corrupt.").line().stop();
            if !self.ask(problem)? {
                return Err(self.no_journal());
            }
            let head = &mut log.head;
            let sequence = high(head, 24);
            for (at, value) in [
                (0, MAGIC),
                (12, self.disk.size),
                (16, log.places.len()),
                (20, 1),
                (28, 0),
                (32, 0),
            ] {
                put_high(head, at, value);
            }
            if !matches!(version, 3 | 4) {
                put_high(head, 4, 4);
            }
            log.end = log.places.len();
            let sequence = sequence.wrapping_add(log.places.len()) & 0xffff_ffff;
            self.empty(&mut log, sequence.max(1))?;
            self.recovered(false)?;
            return Ok(true);
        }
        self.keep_places(&inode)?;
        let failed = high(&log.head, 32) != 0 || word(&self.disk.sb, 58) & 2 != 0;
        // Only a journal on a device of its own serves more than one volume.
        let users = version == 4 && high(&log.head, 0x40) > 1;
        if users {
            self.told("The journal says that more than one filesystem uses it.")?;
            if self.looks() {
                return Err(self.no_journal());
            }
            put_high(&mut log.head, 0x40, 1);
        }
        if start == 0 && !needed {
            if (failed && high(&log.head, 32) != 0 || users) && !self.looks() {
                let sequence = high(&log.head, 24);
                self.empty(&mut log, sequence)?;
                self.recovered(true)?;
            }
            return Ok(users);
        }
        // One that is shorter than its file has lost its end.
        let mut forced = users || end != log.places.len();
        if !needed {
            let problem =
                Problem::new("Superblock needs_recovery flag is clear, but journal has data.")
                    .line()
                    .run()
                    .stop()
                    .quiet();
            let problem = if self.looks() {
                problem.small()
            } else {
                problem
            };
            if !self.ask(problem)? {
                return Ok(false);
            }
            forced = true;
        }
        if self.looks() {
            self.say(
                "Warning: skipping journal recovery because doing a read-only filesystem check.",
            )?;
            return Ok(false);
        }
        (self.tell)(&self.label, Event::Named("recovering journal"))?;
        let found = self.read_log(&log, start)?;
        for target in &found.spoiled {
            let text = format!("JBD2: Invalid checksum recovering data block {target} in log");
            self.say(&text)?;
        }
        let sound = found.damage.is_none();
        let quiet = matches!(found.damage, Some(Damage::Commit(_)));
        match found.damage {
            None => {}
            Some(Damage::Commit(n)) => {
                self.note(&format!(
                    "Journal transaction {n} was corrupt, replay was aborted."
                ))?;
            }
            Some(Damage::Sum) => {
                (self.tell)(&self.label, Event::About("Journal checksum error found in"))?;
            }
            Some(Damage::Sense) => {
                (self.tell)(&self.label, Event::About("Journal corrupted in"))?;
            }
        }
        // What is left of a damaged log must never pass for what comes next.
        let rest = if sound { 0 } else { log.places.len() };
        let empty = found.next == high(&log.head, 24) && start != 0;
        let next = (found.next + rest) & 0xffff_ffff;
        self.replay(&log, &found.copies)?;
        // Nor must a transaction that was cut short, which has the next number.
        self.empty(&mut log, ((next + 1) & 0xffff_ffff).max(1))?;
        self.recovered(failed)?;
        if !quiet && (!sound || empty) {
            // This has the check say why it runs.
            let state = word(&self.disk.sb, 58) & !1;
            put(&mut self.disk.sb, 58, state);
        }
        Ok(forced || quiet)
    }
    /// The superblock keeps a copy of where the journal lies.
    fn keep_places(&mut self, inode: &[u8]) -> Result<()> {
        let mut copy = inode[40..100].to_vec();
        copy.extend_from_slice(&inode[108..112]);
        copy.extend_from_slice(&inode[4..8]);
        let sb = &self.disk.sb;
        if long(sb, 76) == 0 || self.looks() || sb[0xfd] == 1 && sb[0x10c..0x150] == copy {
            return Ok(());
        }
        self.note("Backing up journal inode block information.\n")?;
        self.disk.sb[0xfd] = 1;
        self.disk.sb[0x10c..0x150].copy_from_slice(&copy);
        Ok(())
    }
    /// Go through the log from its start, and keep the last copy of each block
    /// from the transactions that are whole.
    fn read_log(&mut self, log: &Log, start: usize) -> Result<Found> {
        let mut found = Found {
            copies: BTreeMap::new(),
            next: high(&log.head, 24),
            damage: None,
            spoiled: Vec::new(),
        };
        if start == 0 {
            return Ok(found);
        }
        let size = self.disk.size;
        let whole = high(&log.head, 4) == 4 && high(&log.head, 0x24) & SUMS != 0 && log.sums == 0;
        let mut revoked: BTreeMap<usize, usize> = BTreeMap::new();
        // Of the transaction that is being read.
        let mut copies: Vec<(usize, Copy)> = Vec::new();
        let mut withdrawn: Vec<usize> = Vec::new();
        let mut spoiled = Vec::new();
        let mut damage = None;
        let mut state = u32::MAX;
        let mut ended = false;
        let (mut at, mut left) = (start, log.end - log.first);
        while left > 0 {
            let block = self.disk.block(self.f, log.places[at])?;
            if high(&block, 0) != MAGIC || high(&block, 8) != found.next {
                break;
            }
            let mut used = 1;
            match high(&block, 4) {
                DESCRIPTOR => {
                    // One that is damaged still says how far the next block is.
                    let listed = log.tail_fits(&block);
                    if !listed {
                        damage.get_or_insert(Damage::Sum);
                    }
                    let Some(tags) = log.tags(&block) else {
                        break;
                    };
                    used += tags.len();
                    if used > left {
                        break;
                    }
                    if whole {
                        state = crc32_be(state, &block);
                    }
                    let seed = crc32c(log.seed, &(found.next as u32).to_be_bytes());
                    for (i, (target, flags, sum)) in tags.into_iter().enumerate() {
                        let at = log.after(at, 1 + i);
                        let mut good = listed;
                        if log.sums != 0 || whole {
                            let data = self.disk.block(self.f, log.places[at])?;
                            let mask = if log.sums == 3 { u32::MAX } else { 0xffff };
                            if log.sums != 0 && (crc32c(seed, &data) & mask) as usize != sum {
                                damage.get_or_insert(Damage::Sum);
                                good = false;
                                spoiled.push((target, found.next));
                            }
                            if whole {
                                state = crc32_be(state, &data);
                            }
                        }
                        if target >= self.disk.blocks || target * size + size <= 1024 {
                            damage.get_or_insert(Damage::Sense);
                            good = false;
                        }
                        let copy = Copy {
                            at,
                            sequence: found.next,
                            escaped: flags & ESCAPED != 0,
                        };
                        if good {
                            copies.push((target, copy));
                        }
                    }
                }
                REVOKE => {
                    if !log.tail_fits(&block) {
                        damage.get_or_insert(Damage::Sum);
                    }
                    let (list, sound) = log.revoked(&block);
                    withdrawn.extend(list);
                    if !sound {
                        damage.get_or_insert(Damage::Sense);
                    }
                }
                COMMIT => {
                    let broken = if log.sums != 0 {
                        log.sum(&block, 16) != high(&block, 16)
                    } else {
                        whole && block[12] == 1 && high(&block, 16) != state as usize
                    };
                    if broken {
                        found.damage = Some(Damage::Commit(found.next));
                        ended = true;
                        break;
                    }
                    if let Some(damage) = damage.take() {
                        found.damage.get_or_insert(damage);
                    }
                    for target in withdrawn.drain(..) {
                        revoked.insert(target, found.next);
                    }
                    for (target, copy) in copies.drain(..) {
                        found.copies.insert(target, copy);
                    }
                    state = u32::MAX;
                    found.next = found.next.wrapping_add(1) & 0xffff_ffff;
                }
                _ => break,
            }
            left -= used;
            at = log.after(at, used);
        }
        // A transaction without its end was never finished, whatever else is wrong
        // with it. The end of this one or of a later one shows that the log goes on
        // past a block that could not be read.
        if !ended {
            if let Some(later) = self.goes_on(log, at, left, found.next)? {
                found.damage.get_or_insert(Damage::Sense);
                revoked.extend(later.into_iter().map(|target| (target, found.next)));
            }
        }
        let kept =
            |target: &usize, sequence| revoked.get(target).is_none_or(|&last| sequence > last);
        found
            .copies
            .retain(|target, copy| kept(target, copy.sequence));
        spoiled.retain(|(target, sequence)| *sequence < found.next && kept(target, *sequence));
        found.spoiled = spoiled.into_iter().map(|(target, _)| target).collect();
        Ok(found)
    }
    /// Whether the rest of the log holds the end of a transaction that is not
    /// older than this one. The answer has the blocks that those revoke.
    fn goes_on(
        &mut self,
        log: &Log,
        at: usize,
        left: usize,
        next: usize,
    ) -> Result<Option<Vec<usize>>> {
        let size = self.disk.size;
        let (mut done, mut goes_on, mut revoked) = (0, false, Vec::new());
        while done < left {
            let first = log.after(at, done);
            let most = (left - done).min(log.end - first).min((1 << 20) / size);
            let place = log.places[first];
            let count = (1..most)
                .find(|&i| log.places[first + i] != place + i)
                .unwrap_or(most);
            let data = read(self.f, place * size, count * size)?;
            for block in data.chunks_exact(size) {
                let ahead = (high(block, 8) as u32).wrapping_sub(next as u32);
                if high(block, 0) != MAGIC || ahead >= 1 << 31 {
                    continue;
                }
                match high(block, 4) {
                    COMMIT => goes_on = true,
                    REVOKE => revoked.extend(log.revoked(block).0),
                    _ => {}
                }
            }
            done += count;
        }
        Ok(goes_on.then_some(revoked))
    }
    fn replay(&mut self, log: &Log, copies: &BTreeMap<usize, Copy>) -> Result<()> {
        let size = self.disk.size;
        for (&target, copy) in copies {
            let mut data = self.disk.block(self.f, log.places[copy.at])?;
            if copy.escaped {
                put_high(&mut data, 0, MAGIC);
            }
            write(self.f, target * size, &data)?;
        }
        self.written += copies.len() * size / 1024;
        self.f.sync_all()
    }
    /// Mark the journal as empty, once all it held is in its place.
    fn empty(&mut self, log: &mut Log, next: usize) -> Result<()> {
        put_high(&mut log.head, 24, next);
        put_high(&mut log.head, 28, 0);
        put_high(&mut log.head, 32, 0);
        if log.sums != 0 {
            log.head[0x50] = 4;
            let sum = {
                let mut whole = log.head[..1024].to_vec();
                whole[0xfc..0x100].fill(0);
                crc32c(u32::MAX, &whole)
            };
            put_high(&mut log.head, 0xfc, sum as usize);
        }
        write(self.f, log.places[0] * self.disk.size, &log.head)?;
        self.written += self.disk.size / 1024;
        self.f.sync_all()
    }
    /// Read the volume again after the replay, and note that it is done.
    fn recovered(&mut self, failed: bool) -> Result<()> {
        let kept = self.disk.sb[0x10c..0x150].to_vec();
        self.reload()?;
        let sb = &mut self.disk.sb;
        if long(sb, 76) > 0 {
            sb[0xfd] = 1;
            sb[0x10c..0x150].copy_from_slice(&kept);
        }
        let incompat = long(sb, 96) & !NEEDS_RECOVERY;
        put32(sb, 96, incompat);
        if failed {
            let state = word(sb, 58) | 2;
            put(sb, 58, state);
        }
        self.stamp();
        self.write_superblock()?;
        self.f.sync_all()
    }
}

#[test]
fn a_descriptor_of_the_journal_is_read() {
    let mut log = Log {
        places: Vec::new(),
        head: Vec::new(),
        first: 1,
        end: 1024,
        sums: 0,
        wide: false,
        seed: 0,
    };
    // The first tag carries the UUID of the journal, and the second is the last.
    let mut block = vec![0; 1024];
    put_high(&mut block, 12, 500);
    put_high(&mut block, 36, 501);
    block[43] = (SAME_UUID | LAST | ESCAPED) as u8;
    assert_eq!(log.tags(&block).unwrap(), [(500, 0, 0), (501, 11, 0)]);
    log.wide = true;
    put_high(&mut block, 20, 1);
    put_high(&mut block, 40, 501);
    put_high(&mut block, 44, SAME_UUID | LAST);
    let tags = log.tags(&block).unwrap();
    assert_eq!(tags[0].0, 1 << 32 | 500);
    assert_eq!(tags.len(), 2);
    // No tag is the last.
    assert!(log.tags(&[0; 1024]).is_none());
    assert_eq!((log.after(1000, 30), log.after(1023, 1)), (7, 1));
}
