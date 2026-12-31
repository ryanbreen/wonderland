//! What the journal of ext3 and ext4 holds is written to its place before
//! anything else is looked at, by "Journal (jbd2)" in the kernel.org ext4
//! documentation. Only whole transactions count. A block of data that is damaged
//! stays in the journal, and the replay ends before a transaction that does not
//! say for sure what it holds. The volume is checked then.
use super::super::apart;
use super::super::files::{mode, Use};
use super::super::header::kept_for_fast;
use super::super::layout::*;
use super::super::*;
use super::fast::is_unfit;
use super::volume::Volume;
use super::{understood, Event, Halt, Problem};
use crate::crc::{crc32_be, crc32c};
use std::collections::{BTreeMap, BTreeSet};
mod pen;
pub(in crate::admin) use pen::Pen;

/// mke2fs(8): a journal has no more blocks than this.
const MOST: usize = 10_240_000;

/// The most bytes of a damaged log that are held in memory to see what it would
/// do.
pub(super) const HELD: usize = 1 << 30;

pub(in crate::admin) const MAGIC: usize = 0xc03b_3998;
pub(in crate::admin) const DESCRIPTOR: usize = 1;
pub(in crate::admin) const COMMIT: usize = 2;
pub(in crate::admin) const REVOKE: usize = 5;

/// The checksums that only transactions as a whole have.
const SUMS: usize = 1;
const REVOKES: usize = 1;
const WIDE_NUMBERS: usize = 2;
const LATE_COMMITS: usize = 4;
const SUMS_2: usize = 8;
const SUMS_3: usize = 16;
const FAST_COMMITS: usize = 32;

pub(in crate::admin) const ESCAPED: usize = 1;
const SAME_UUID: usize = 2;
const LAST: usize = 8;

/// A number of the journal, which begins with its highest byte.
pub(in crate::admin) fn high(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}
pub(in crate::admin) fn put_high(b: &mut [u8], at: usize, value: usize) {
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
#[derive(Clone, Copy)]
struct Copy {
    /// Its place in the log.
    at: usize,
    /// How many transactions came before, because their numbers begin again at
    /// zero.
    turn: usize,
    escaped: bool,
}
pub(in crate::admin) struct Log {
    /// Where each block of the journal lies.
    pub places: Vec<usize>,
    pub head: Vec<u8>,
    pub first: usize,
    /// The log ends before this one.
    pub end: usize,
    /// How many blocks behind the log are kept for fast commits. The first is not used.
    pub fast: usize,
    /// The checksums of version 2, or of version 3.
    sums: usize,
    wide: bool,
    seed: u32,
}
impl Log {
    /// What the superblock of a journal says of it.
    pub fn new(head: Vec<u8>, places: Vec<usize>) -> Self {
        let mut log = Self {
            places,
            first: high(&head, 20),
            end: high(&head, 16),
            fast: 0,
            sums: 0,
            wide: false,
            seed: crc32c(u32::MAX, &head[0x30..0x40]),
            head,
        };
        let incompat = log.incompat();
        log.sums = match incompat & (SUMS_2 | SUMS_3) {
            0 => 0,
            SUMS_2 => 2,
            _ => 3,
        };
        log.wide = incompat & WIDE_NUMBERS != 0;
        if incompat & FAST_COMMITS != 0 {
            log.fast = kept_for_fast(&log.head).min(log.end);
            log.end -= log.fast;
        }
        log
    }
    fn incompat(&self) -> usize {
        if high(&self.head, 4) == 3 {
            0
        } else {
            high(&self.head, 0x28)
        }
    }
    /// The kind of features that the journal has and that are not known.
    fn unknown(&self) -> Option<&'static str> {
        const KNOWN: usize = REVOKES | WIDE_NUMBERS | LATE_COMMITS | SUMS_2 | SUMS_3 | FAST_COMMITS;
        let kinds = [(0x28, KNOWN, "incompatible"), (0x2c, 0, "read-only")];
        let has = |&(at, known, _): &(usize, usize, _)| high(&self.head, at) & !known != 0;
        let found = kinds.into_iter().find(has)?;
        (high(&self.head, 4) == 4).then_some(found.2)
    }
    /// Whether the superblock can be that of a journal with blocks of this size.
    fn is_sound(&self, size: usize) -> bool {
        let (start, sums) = (high(&self.head, 28), self.incompat() & (SUMS_2 | SUMS_3));
        let mut whole = self.head[..1024].to_vec();
        whole[0xfc..0x100].fill(0);
        matches!(high(&self.head, 4), 3 | 4)
            && high(&self.head, 12) == size
            && self.first + 2 <= self.end
            && self.end + self.fast <= self.places.len()
            && self.first > 0
            && (start == 0 || (self.first..self.end).contains(&start))
            && sums != SUMS_2 | SUMS_3
            && (sums == 0
                || self.head[0x50] == 4
                    && crc32c(u32::MAX, &whole) as usize == high(&self.head, 0xfc))
    }
    /// Give the superblock of the journal its checksum.
    pub fn sign(&mut self) {
        if self.sums != 0 {
            self.head[0x50] = 4;
            let mut whole = self.head[..1024].to_vec();
            whole[0xfc..0x100].fill(0);
            put_high(&mut self.head, 0xfc, crc32c(u32::MAX, &whole) as usize);
        }
    }
    /// The blocks of a transaction that writes these.
    pub fn transaction(
        &self,
        number: usize,
        blocks: &[(usize, Vec<u8>)],
        time: usize,
    ) -> Result<Vec<Vec<u8>>> {
        self.pages(number, blocks, &[], time)
    }
    /// How many blocks a descriptor block lists at most.
    fn listed(&self) -> usize {
        let (short, tail) = self.tag_sizes();
        (self.head.len() - tail - 12 - 16) / short
    }
    /// Whether the log can have a transaction that writes so many blocks.
    fn has_room(&self, count: usize) -> bool {
        count + count.div_ceil(self.listed()) < self.end - self.first
    }
    /// The same, for one that says also of which blocks older copies count no more. The last
    /// block is the end of the transaction.
    fn pages(
        &self,
        number: usize,
        blocks: &[(usize, Vec<u8>)],
        revoked: &[usize],
        time: usize,
    ) -> Result<Vec<Vec<u8>>> {
        let size = self.head.len();
        let (short, _) = self.tag_sizes();
        let tail = if self.sums == 0 { 0 } else { 4 };
        let header = |kind: usize| {
            let mut b = vec![0; size];
            for (at, value) in [(0, MAGIC), (4, kind), (8, number)] {
                put_high(&mut b, at, value);
            }
            b
        };
        let seed = crc32c(self.seed, &(number as u32).to_be_bytes());
        let mut pages = Vec::new();
        for part in blocks.chunks(self.listed()) {
            let mut list = header(DESCRIPTOR);
            let mut at = 12;
            let mut data = Vec::new();
            for (i, (target, block)) in part.iter().enumerate() {
                let mut block = block.clone();
                let mut flags = if i == 0 { 0 } else { SAME_UUID };
                if i + 1 == part.len() {
                    flags |= LAST;
                }
                if high(&block, 0) == MAGIC {
                    put_high(&mut block, 0, 0);
                    flags |= ESCAPED;
                }
                if target >> 32 != 0 && !self.wide {
                    return Err(bad());
                }
                let sum = crc32c(seed, &block) as usize;
                put_high(&mut list, at, target & 0xffff_ffff);
                if self.sums == 3 {
                    put_high(&mut list, at + 4, flags);
                    put_high(&mut list, at + 8, target >> 32);
                    put_high(&mut list, at + 12, sum);
                } else {
                    let sum = if self.sums == 2 { sum & 0xffff } else { 0 };
                    put_high(&mut list, at + 4, sum << 16 | flags);
                    if self.wide {
                        put_high(&mut list, at + 8, target >> 32);
                    }
                }
                at += short;
                if i == 0 {
                    list[at..at + 16].copy_from_slice(&self.head[0x30..0x40]);
                    at += 16;
                }
                data.push(block);
            }
            if tail > 0 {
                let sum = self.sum(&list, size - 4);
                put_high(&mut list, size - 4, sum);
            }
            pages.push(list);
            pages.extend(data);
        }
        // A checksum over all counts the lists of blocks with their data, and nothing else.
        let whole = pages.iter().fold(u32::MAX, |sum, page| crc32_be(sum, page));
        pages.extend(self.revoking(number, revoked));
        let mut end = header(COMMIT);
        put_high(&mut end, 0x30, time >> 32);
        put_high(&mut end, 0x34, time & 0xffff_ffff);
        if self.sums != 0 {
            let sum = self.sum(&end, 16);
            put_high(&mut end, 16, sum);
        } else if self.sums_whole() {
            // CRC32, of 4 bytes.
            (end[12], end[13]) = (1, 4);
            put_high(&mut end, 16, whole as usize);
        }
        pages.push(end);
        Ok(pages)
    }
    /// Whether each transaction has a checksum as a whole.
    fn sums_whole(&self) -> bool {
        high(&self.head, 4) == 4 && high(&self.head, 0x24) & SUMS != 0 && self.sums == 0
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
    pub fn after(&self, at: usize, count: usize) -> usize {
        self.first + (at - self.first + count) % (self.end - self.first)
    }
    /// How long each entry of a descriptor block is, and the checksum at its end.
    fn tag_sizes(&self) -> (usize, usize) {
        let short = if self.sums == 3 {
            16
        } else {
            // Two bytes that nothing uses end each entry of version 2: Debian's
            // programs write and read them so.
            8 + if self.wide { 4 } else { 0 } + if self.sums == 2 { 2 } else { 0 }
        };
        (short, if self.sums == 0 { 0 } else { 4 })
    }
    /// What a descriptor block lists: a block of the volume, the flags, and the
    /// checksum of the data.
    pub fn tags(&self, block: &[u8]) -> Option<Vec<(usize, usize, usize)>> {
        let (short, tail) = self.tag_sizes();
        let end = block.len() - tail;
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
    pub fn revoked(&self, block: &[u8]) -> (Vec<usize>, bool) {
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
    /// Every copy of the superblock, also those that a later one takes the place of.
    supers: Vec<Copy>,
    /// The number of the first transaction that is not replayed.
    next: usize,
    damage: Option<Damage>,
    /// Where copies belong that are not what was logged.
    spoiled: Vec<usize>,
    /// Later transactions may have given blocks up, and it is not known which.
    unsure: bool,
    /// Where the next transaction would be, and how many blocks of the log are left for it.
    room: (usize, usize),
}
/// The transactions after the place where the replay ends.
#[derive(Default)]
struct Rest {
    /// There are some.
    there: bool,
    /// The blocks that they gave up.
    revoked: Vec<usize>,
    /// Some of these blocks cannot be read.
    unread: bool,
}

impl Volume<'_> {
    /// The words of the original for a journal that cannot be used, where it
    /// stops as well.
    pub fn no_journal(&mut self) -> Error {
        self.tally.errors = true;
        Error::other(Halt::Journal)
    }
    /// The inode of the journal and where its blocks lie, unless it is damaged.
    pub fn journal_places(&mut self, n: usize) -> Option<(Vec<u8>, Vec<usize>)> {
        if n == 0 || n > self.inodes() {
            return None;
        }
        let inode = self.inode(n).ok()?;
        self.disk.check_inode(n, &inode).ok()?;
        if mode(&inode) >> 12 != 8 || word(&inode, 26) == 0 {
            return None;
        }
        let (mut places, mut runs) = (Vec::new(), Vec::new());
        for run in self.disk.map(self.f, n, &inode).ok()? {
            if let Use::Data(first) = run.place {
                if first != places.len() || run.unwritten || first + run.count > MOST {
                    return None;
                }
                places.extend(run.block..run.block + run.count);
                runs.push((run.block, run.count));
            }
        }
        // A block that is there twice would make a log of any length out of little.
        runs.sort_unstable();
        if runs.windows(2).any(|two| two[0].0 + two[0].1 > two[1].0) {
            return None;
        }
        // mke2fs(8): a journal has at least 1024 blocks. The upper half of its size
        // is looked at with the other inodes.
        let size = places.len() * self.disk.size;
        (places.len() >= 1024 && long(&inode, 4) == size & 0xffff_ffff).then_some((inode, places))
    }
    /// Check the journal, and write what it holds to its place. The answer says
    /// whether the volume needs a check for it.
    pub fn journal(&mut self) -> Result<bool> {
        // A journal on a device of its own is named by its UUID.
        if self.has_journal_apart() {
            let (head, places) = self.journal_apart()?;
            let needed = self.disk.incompat() & NEEDS_RECOVERY != 0;
            return self.use_log(head, places, None, needed);
        }
        let needed = self.disk.incompat() & NEEDS_RECOVERY != 0;
        let mut named = self.disk.compat() & JOURNAL != 0;
        if needed && !named {
            let n = long(&self.disk.sb, 0xe0);
            let there = self.journal_in(n)?.is_some() || self.find_journal(n)?.is_some();
            let problem = if there {
                // The original clears both flags, and what the journal holds is lost.
                Problem::new(
                    "Superblock has_journal flag is clear, but a journal is present, and has to be replayed.",
                )
            } else {
                Problem::new("Superblock needs_recovery flag is set, but no journal is present.")
                    .clear()
                    .stop()
            };
            let yes = self.ask(problem.line())?;
            if !yes && !(there && self.looks()) {
                return Err(self.no_journal());
            }
            let (compat, incompat) = (self.disk.compat(), self.disk.incompat());
            if there {
                named = true;
                put32(&mut self.disk.sb, 92, compat | JOURNAL);
            } else {
                put32(&mut self.disk.sb, 96, incompat & !NEEDS_RECOVERY);
            }
        }
        let needed = needed && named;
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
        if found.is_none() {
            let there = self.journal_places(n).is_some();
            found = self.find_journal(n)?;
            let Some((_, places)) = &found else {
                if !self.drop_journal(n, there)? {
                    return Err(self.no_journal());
                }
                return Ok(true);
            };
            head = self.disk.block(self.f, places[0])?;
        }
        let Some((inode, places)) = found else {
            return Err(self.no_journal());
        };
        if !named {
            return Ok(false);
        }
        self.use_log(head, places, Some(&inode), needed)
    }
    /// Whether the volume has its journal on another device.
    pub fn has_journal_apart(&self) -> bool {
        let sb = &self.disk.sb;
        self.disk.compat() & JOURNAL != 0 && long(sb, 0xe0) == 0 && sb[0xd0..0xe0] != [0; 16]
    }
    /// Open the device with the journal. The answer is the superblock of the journal, and
    /// where its blocks lie on that device, which it counts from the start of that.
    fn journal_apart(&mut self) -> Result<(Vec<u8>, Vec<usize>)> {
        let uuid = self.disk.sb[0xd0..0xe0].to_vec();
        let path = match &self.journal_path {
            Some(path) => Some(path.clone()),
            None => {
                let text = Uuid(uuid.clone().try_into().unwrap()).to_string();
                bu_probe::tags::device(OsStr::new(&format!("UUID={text}")))
            }
        };
        let Some(path) = path else {
            self.told("Can't find external journal")?;
            self.tally.errors = true;
            return Err(Error::other(Halt::Elsewhere));
        };
        let opened = if self.looks() {
            File::open(&path)
        } else {
            bu_probe::image(&path, true).and_then(crate::writable)
        };
        let mut f = match opened {
            Ok(f) => f,
            Err(e) => {
                let text = format!("{}: {}", path.display(), bu_diag::file_error(&e));
                self.told(&text)?;
                self.tally.errors = true;
                return Err(Error::other(Halt::Elsewhere));
            }
        };
        let any = How {
            any: true,
            journal: true,
            ..How::default()
        };
        let disk = Disk::open(&mut f, any).ok();
        let disk = disk
            .filter(|disk| disk.incompat() & JOURNAL_DEVICE != 0 && disk.size == self.disk.size);
        let Some(disk) = disk else {
            self.told("External journal has bad superblock")?;
            self.tally.errors = true;
            return Err(Error::other(Halt::Elsewhere));
        };
        // Its superblock is in the block after that of the device.
        let at = 1024 / disk.size + 1;
        let mut head = read(&mut f, at * disk.size, disk.size)?;
        if high(&head, 0) == MAGIC && high(&head, 4) == 3 {
            let text = format!("Cannot use the external journal: {}", apart::FIRST_VERSION);
            return Err(self.not_ours(&text)?);
        }
        // What waits in it goes to no other volume than the one that it is from, and it is
        // not written to either. A copy of a volume names the same journal as the volume.
        let users = apart::users_for(&head, &self.disk.sb[104..120]);
        let owners = apart::owners(&users);
        if disk.sb[104..120] != uuid[..] {
            let text = format!("External journal does not belong to this filesystem, but {owners}");
            return Err(self.not_ours(&text)?);
        }
        if users.len() != 1 || users[0] != self.disk.sb[104..120] {
            let text = format!("External journal belongs {owners}, and not to this one alone");
            return Err(self.not_ours(&text)?);
        }
        let end = (bu_probe::size(&f)? as usize / disk.size).min(disk.blocks);
        if high(&head, 0) != MAGIC || end <= at + 1024 || end > MOST {
            return Err(self.no_journal());
        }
        let mut places: Vec<usize> = (0..end).collect();
        places[0] = at;
        if users != apart::users_of(&head) && !self.looks() {
            // tune2fs gave the volume this UUID, and was cut short before the list had it. An
            // undo file cannot hold what this device had, and what is there is enough to find
            // it the next time, so that it stays then.
            apart::name_users(&mut head, &users);
            if self.log.is_none() {
                write(&mut f, at * self.disk.size, &head[..1024])?;
            }
        }
        self.apart = Some(f);
        Ok((head, places))
    }
    /// Say why the journal on another device is not the one of this volume, which ends the
    /// check before anything is written.
    fn not_ours(&mut self, text: &str) -> Result<Error> {
        self.told(text)?;
        self.tally.errors = true;
        Ok(Error::other(Halt::Elsewhere))
    }
    /// Blocks of the journal, by their place on the device that has it.
    pub fn log_blocks(&mut self, at: usize, count: usize) -> Result<Vec<u8>> {
        let size = self.disk.size;
        read(
            self.apart.as_mut().unwrap_or(self.f),
            at * size,
            count * size,
        )
    }
    /// Refuse to write to a journal on another device where an undo file is asked for, as that
    /// has the blocks of one device.
    fn can_undo(&mut self) -> Result<()> {
        if self.apart.is_some() && self.log.is_some() {
            self.told("An undo file cannot hold what a journal on another device had.")?;
            return Err(self.no_journal());
        }
        Ok(())
    }
    /// Check a journal that was found, and write what it holds to its place.
    fn use_log(
        &mut self,
        head: Vec<u8>,
        places: Vec<usize>,
        inode: Option<&[u8]>,
        needed: bool,
    ) -> Result<bool> {
        let version = high(&head, 4);
        let start = high(&head, 28);
        let mut log = Log::new(head, places);
        let end = log.end;
        if let Some(what) = log.unknown() {
            let text = format!("Journal superblock has an unknown {what} feature flag set.");
            self.hide(Problem::new(text).line().abort())?;
            return Err(self.no_journal());
        }
        if !log.is_sound(self.disk.size) {
            // The original empties such a journal, and with it what was not yet
            // written to its place. That goes only with an answer.
            let problem = Problem::new("Journal superblock is corrupt.").line().stop();
            if !self.ask(problem)? {
                return Err(self.no_journal());
            }
            self.can_undo()?;
            let first = if self.apart.is_some() {
                log.places[0] + 1
            } else {
                1
            };
            let head = &mut log.head;
            let sequence = high(head, 24);
            for (at, value) in [
                (0, MAGIC),
                (12, self.disk.size),
                (16, log.places.len()),
                (20, first),
                (28, 0),
                (32, 0),
            ] {
                put_high(head, at, value);
            }
            if !matches!(version, 3 | 4) {
                put_high(head, 4, 4);
            }
            (log.first, log.end, log.fast) = (first, log.places.len(), 0);
            let sequence = sequence.wrapping_add(log.places.len()) & 0xffff_ffff;
            self.recovered(&mut log, sequence.max(1), false, true)?;
            return Ok(true);
        }
        if let Some(inode) = inode {
            self.keep_places(inode)?;
        }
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
                self.can_undo()?;
                let sequence = high(&log.head, 24);
                self.recovered(&mut log, sequence, true, users)?;
            }
            return Ok(users);
        }
        // One that is shorter than its file has lost its end.
        let mut forced = users || end + log.fast != log.places.len();
        let bare = "Superblock needs_recovery flag is clear, but journal has data.";
        if !needed && self.copy.is_some() {
            // That is as old as the copy, and what waits in the journal is not.
            self.told(bare)?;
            self.told("Recovery flag not set in backup superblock, so running journal anyway.")?;
            if self.looks() {
                self.ask(Problem::new("").after("").verb("Clear journal", "CLEARED"))?;
                return Ok(false);
            }
            forced = true;
        } else if !needed {
            let problem = Problem::new(bare).line().run().stop().quiet();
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
        self.can_undo()?;
        (self.tell)(&self.label, Event::Named("recovering journal"))?;
        let found = self.read_log(&log, start)?;
        if self.apart.is_some() {
            // Another volume can have had the journal before, or have it by the same name.
            for copy in &found.supers {
                let sb = self.logged(&log, copy)?;
                let user = &sb[1024 % self.disk.size..][104..120];
                if *user != self.disk.sb[104..120] {
                    let user = Uuid(user.try_into().unwrap());
                    let text = format!(
                        "External journal holds changes of the filesystem with the UUID {user}, and not of this one"
                    );
                    return Err(self.not_ours(&text)?);
                }
            }
        }
        if found.unsure && self.reused(&log, &found.copies)? {
            let text = "The journal is damaged, and may give up a block that a file has now.";
            self.leave(Problem::new(text).line().run())?;
            return Err(Error::other(Halt::Stopped));
        }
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
        self.replay(&log, &found.copies)?;
        let fast = match sound {
            true => self.fast_commits(&mut log, &found)?,
            false => None,
        };
        self.followed = fast.is_some() && !forced;
        forced |= fast.is_some();
        let empty = found.next == high(&log.head, 24) && start != 0 && fast.is_none();
        let next = (found.next + rest + usize::from(fast.is_some())) & 0xffff_ffff;
        // Nor must a transaction that was cut short, which has the next number.
        let next = ((next + 1) & 0xffff_ffff).max(1);
        self.recovered(&mut log, next, failed, forced || !sound || empty)?;
        if let Some(state) = fast {
            // The mark on the disk is for a check that does not come to its end.
            let failed = if failed { 2 } else { 0 };
            put(&mut self.disk.sb, 58, state | failed);
        }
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
            supers: Vec::new(),
            next: high(&log.head, 24),
            damage: None,
            spoiled: Vec::new(),
            unsure: false,
            room: (log.first, log.end - log.first),
        };
        if start == 0 {
            return Ok(found);
        }
        let size = self.disk.size;
        let whole = log.sums_whole();
        let mut revoked: BTreeMap<usize, usize> = BTreeMap::new();
        // Of the transaction that is being read.
        let mut copies: Vec<(usize, Copy)> = Vec::new();
        let mut withdrawn: Vec<usize> = Vec::new();
        let mut spoiled = Vec::new();
        let mut damage = None;
        let mut state = u32::MAX;
        let mut turn = 0;
        found.room = (start, log.end - log.first);
        // Why the replay ends, when more comes after that.
        let mut end = Damage::Sense;
        let (mut at, mut left) = (start, log.end - log.first);
        while left > 0 {
            let block = self.log_blocks(log.places[at], 1)?;
            if high(&block, 0) != MAGIC || high(&block, 8) != found.next {
                break;
            }
            let mut used = 1;
            match high(&block, 4) {
                DESCRIPTOR => {
                    // Without what one lists, what later ones build on is missing.
                    if !log.tail_fits(&block) {
                        end = Damage::Sum;
                        break;
                    }
                    let outside =
                        |target: usize| target >= self.disk.blocks || (target + 1) * size <= 1024;
                    let tags = log.tags(&block);
                    let Some(tags) = tags.filter(|tags| !tags.iter().any(|tag| outside(tag.0)))
                    else {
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
                        let mut good = true;
                        if log.sums != 0 || whole {
                            let data = self.log_blocks(log.places[at], 1)?;
                            let mask = if log.sums == 3 { u32::MAX } else { 0xffff };
                            if log.sums != 0 && (crc32c(seed, &data) & mask) as usize != sum {
                                damage.get_or_insert(Damage::Sum);
                                good = false;
                                spoiled.push((target, turn));
                            }
                            if whole {
                                state = crc32_be(state, &data);
                            }
                        }
                        let copy = Copy {
                            at,
                            turn,
                            escaped: flags & ESCAPED != 0,
                        };
                        if good {
                            copies.push((target, copy));
                        }
                    }
                }
                REVOKE => {
                    if !log.tail_fits(&block) {
                        end = Damage::Sum;
                        break;
                    }
                    let (list, sound) = log.revoked(&block);
                    withdrawn.extend(list);
                    if !sound {
                        break;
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
                        break;
                    }
                    if let Some(damage) = damage.take() {
                        found.damage.get_or_insert(damage);
                    }
                    for target in withdrawn.drain(..) {
                        revoked.insert(target, turn);
                    }
                    for (target, copy) in copies.drain(..) {
                        if target == 1024 / size {
                            found.supers.push(copy);
                        }
                        found.copies.insert(target, copy);
                    }
                    state = u32::MAX;
                    turn += 1;
                    found.next = found.next.wrapping_add(1) & 0xffff_ffff;
                    found.room = (log.after(at, 1), left - 1);
                }
                _ => break,
            }
            left -= used;
            at = log.after(at, used);
        }
        // A transaction without its end was never finished, whatever else is wrong
        // with it. The end of this one or of a later one shows that the log goes on
        // past a block that could not be read.
        let cut = matches!(found.damage, Some(Damage::Commit(_)));
        let rest = self.goes_on(log, at, left, found.next, cut)?;
        if rest.there {
            found.damage.get_or_insert(end);
            // Blocks that later transactions gave up can be those of files by now.
            let later = withdrawn.into_iter().chain(rest.revoked);
            revoked.extend(later.map(|target| (target, turn)));
            found.unsure = !cut || rest.unread;
        }
        let kept = |target: &usize, turn| revoked.get(target).is_none_or(|&last| turn > last);
        found.copies.retain(|target, copy| kept(target, copy.turn));
        spoiled.retain(|(target, at)| *at < turn && kept(target, *at));
        found.spoiled = spoiled.into_iter().map(|(target, _)| target).collect();
        Ok(found)
    }
    /// Whether the rest of the log holds the end of a transaction that is not
    /// older than this one, or younger than one whose end is damaged.
    fn goes_on(
        &mut self,
        log: &Log,
        at: usize,
        left: usize,
        next: usize,
        cut: bool,
    ) -> Result<Rest> {
        let size = self.disk.size;
        let (mut done, mut rest) = (0, Rest::default());
        while done < left {
            let first = log.after(at, done);
            let most = (left - done).min(log.end - first).min((1 << 20) / size);
            let place = log.places[first];
            let count = (1..most)
                .find(|&i| log.places[first + i] != place + i)
                .unwrap_or(most);
            let data = self.log_blocks(place, count)?;
            for block in data.chunks_exact(size) {
                let ahead = (high(block, 8) as u32).wrapping_sub(next as u32);
                if high(block, 0) != MAGIC || ahead >= 1 << 31 {
                    continue;
                }
                match high(block, 4) {
                    COMMIT => rest.there |= ahead > 0 || !cut,
                    REVOKE => {
                        let (list, sound) = log.revoked(block);
                        rest.revoked.extend(list);
                        rest.unread |= !sound || !log.tail_fits(block);
                    }
                    _ => {}
                }
            }
            done += count;
        }
        Ok(rest)
    }
    /// A block as it was logged.
    fn logged(&mut self, log: &Log, copy: &Copy) -> Result<Vec<u8>> {
        let mut data = self.log_blocks(log.places[copy.at], 1)?;
        if copy.escaped {
            put_high(&mut data, 0, MAGIC);
        }
        Ok(data)
    }
    /// Whether one of the copies belongs where a file has its data, once they are
    /// in their places. A block that was given up can go to a file, and so can one
    /// that a file has logged. What the groups keep for themselves is never given
    /// up. Nor can that be told of a log that is too large.
    fn reused(&mut self, log: &Log, copies: &BTreeMap<usize, Copy>) -> Result<bool> {
        if copies.len() * self.disk.size > HELD {
            return Ok(true);
        }
        let mut loose = BTreeSet::new();
        for (&target, copy) in copies {
            let g = target.saturating_sub(self.disk.first) / self.disk.per;
            if !self.own(g).iter().any(|range| range.contains(&target)) {
                loose.insert(target);
            }
            let data = self.logged(log, copy)?;
            self.stage(target, data);
        }
        // The log can have newer descriptors and directories, too. It can also have older
        // ones, that do not name a file yet.
        let staged = std::mem::take(&mut self.disk.staged);
        let names = self.names()?.to_vec();
        self.disk.staged = staged;
        let table = self.table.clone();
        let found = self
            .staged_table()
            .and_then(|()| self.has_data_in(&loose, &names));
        self.disk.staged.clear();
        self.table = table;
        self.named = None;
        found
    }
    /// Read the descriptors of all groups again, with what is staged.
    fn staged_table(&mut self) -> Result<()> {
        let (size, len) = (self.disk.size, self.disk.desc);
        for g in 0..self.count() {
            let at = self.disk.descriptor_offset(g);
            let block = self.block(at / size)?;
            self.table[g * len..][..len].copy_from_slice(&block[at % size..][..len]);
        }
        self.named = None;
        Ok(())
    }
    /// Whether files have data in these blocks. Those with names on the disk as it is
    /// count as well.
    fn has_data_in(&mut self, blocks: &BTreeSet<usize>, names: &[u8]) -> Result<bool> {
        if blocks.is_empty() {
            return Ok(false);
        }
        let bytes = self.disk.inode_bytes();
        for g in 0..self.count() {
            let group = self.group(g);
            if group.says(INODES_UNUSED) {
                continue;
            }
            let used = if group.expected == Some(group.sum) {
                self.disk.ipg.saturating_sub(group.unused)
            } else {
                self.disk.ipg
            };
            let table = self.run(group.table, self.disk.table)?;
            for (i, inode) in table.chunks_exact(bytes).take(used).enumerate() {
                let n = g * self.disk.ipg + i + 1;
                let named = names[n] != 0 || names[0] != 0;
                let there = named && !self.is_gone(inode);
                if !matches!(mode(inode) >> 12, 8 | 10) || !there && !self.is_live(n, inode)? {
                    continue;
                }
                // Of a damaged file, nothing can be told.
                let Ok(runs) = self.disk.map(self.f, n, inode) else {
                    return Ok(true);
                };
                let mut runs = runs.iter().filter(|run| matches!(run.place, Use::Data(_)));
                if runs.any(|run| {
                    let range = run.block..run.block + run.count;
                    blocks.range(range).next().is_some()
                }) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    fn replay(&mut self, log: &Log, copies: &BTreeMap<usize, Copy>) -> Result<()> {
        let size = self.disk.size;
        if let Some(copy) = copies.get(&(1024 / size)) {
            // A feature can be so new that only the journal has it.
            let sb = self.logged(log, copy)?[1024 % size..][..1024].to_vec();
            let any = How {
                any: true,
                ..How::default()
            };
            understood(&sb)?;
            if Disk::of(sb, any)?.size != size {
                return Err(CORRUPT.into());
            }
        }
        self.is_ours()?;
        self.keep(copies.keys().map(|&at| at..at + 1))?;
        for (&target, copy) in copies {
            let data = self.logged(log, copy)?;
            write(self.f, target * size, &data)?;
        }
        self.written += copies.len() * size / 1024;
        settle(self.f)
    }
    /// Do what the fast commits say that follow the last transaction. All that changes with that
    /// goes to the log as one more transaction before anything is written to its place, so that
    /// a cut leaves either the fast commits or that. The answer is the state of the volume
    /// before that, where there were some: a check of all of it has to follow.
    fn fast_commits(&mut self, log: &mut Log, found: &Found) -> Result<Option<usize>> {
        let Some(commits) = self.find_fast(log, found.next)? else {
            return Ok(None);
        };
        self.read_again()?;
        let state = word(&self.disk.sb, 58);
        let mut done = self.do_fast(log, commits.last, true);
        if done
            .as_ref()
            .is_ok_and(|made| !log.has_room(made.blocks.len()))
        {
            // The orphans can wait for the check.
            self.read_again()?;
            done = self.do_fast(log, commits.last, false);
        }
        let changes = match done {
            Ok(changes) => changes,
            Err(e) if !is_unfit(&e) => return Err(e),
            Err(_) => {
                self.read_again()?;
                let text = "The fast commits of the journal do not fit the volume.";
                let problem = Problem::new(text).line().verb("Leave them out", "LEFT OUT");
                if !self.ask(problem.stop())? {
                    return Err(self.no_journal());
                }
                return Ok(Some(state));
            }
        };
        if changes.passed > 0 {
            let (n, s) = (changes.passed, if changes.passed == 1 { "" } else { "s" });
            let text = format!("{n} record{s} of the fast commits cannot be true of the volume.");
            let problem = Problem::new(text).line();
            if !self.ask(problem.verb("Leave them out", "LEFT OUT"))? {
                return Err(self.no_journal());
            }
        }
        self.append(log, found, &changes.blocks)?;
        self.is_ours()?;
        self.write_blocks(changes.blocks)?;
        for text in changes.notes {
            self.note(&text)?;
        }
        if commits.damaged {
            (self.tell)(&self.label, Event::About("Journal corrupted in"))?;
        }
        Ok(Some(state))
    }
    /// Write blocks to the log as a transaction behind those that it has, or as its first one
    /// where that is too long.
    fn append(&mut self, log: &mut Log, found: &Found, blocks: &[(usize, Vec<u8>)]) -> Result<()> {
        if !log.has_room(blocks.len()) {
            return Err(self.no_room_in_log()?);
        }
        let pages = log.transaction(found.next, blocks, self.time)?;
        let (mut at, left) = found.room;
        let begins = pages.len() > left;
        if begins {
            // All that the log has is in its place by now.
            at = log.first;
            self.point(log, found.next, 0)?;
        }
        self.is_ours()?;
        // The last block is what makes it count.
        let last = pages.len() - 1;
        for (i, page) in pages.iter().enumerate() {
            if i == last {
                self.settle_log()?;
            }
            let place = log.places[log.after(at, i)];
            self.write_log(place, page)?;
        }
        self.settle_log()?;
        if begins {
            self.point(log, found.next, at)?;
        }
        Ok(())
    }
    fn no_room_in_log(&mut self) -> Result<Error> {
        self.told("The journal has no room for what its fast commits change.")?;
        Ok(self.no_journal())
    }
    fn write_log(&mut self, place: usize, data: &[u8]) -> Result<()> {
        let at = place * self.disk.size;
        if let Some(f) = &mut self.apart {
            return write(f, at, data);
        }
        self.keep([place..place + 1])?;
        self.written += self.disk.size / 1024;
        write(self.f, at, data)
    }
    fn settle_log(&mut self) -> Result<()> {
        settle(self.apart.as_mut().unwrap_or(self.f))
    }
    /// Have the superblock of the journal say where the log begins, and with which transaction.
    fn point(&mut self, log: &mut Log, next: usize, start: usize) -> Result<()> {
        put_high(&mut log.head, 24, next);
        put_high(&mut log.head, 28, start);
        log.sign();
        self.write_log(log.places[0], &log.head)?;
        self.settle_log()
    }
    /// Mark the journal as empty, once all it held is in its place.
    fn empty(&mut self, log: &mut Log, next: usize) -> Result<()> {
        self.is_ours()?;
        put_high(&mut log.head, 32, 0);
        self.point(log, next, 0)
    }
    /// Read the volume again after something was written to its place.
    fn read_again(&mut self) -> Result<()> {
        let kept = self.disk.sb[0x10c..0x150].to_vec();
        let number = long(&self.disk.sb, 0xe0);
        self.reload()?;
        // Where the journal was found is right even if the superblock says otherwise.
        self.journal_is(number);
        let apart = self.apart.is_some();
        let sb = &mut self.disk.sb;
        if long(sb, 76) > 0 && !apart {
            sb[0xfd] = 1;
            sb[0x10c..0x150].copy_from_slice(&kept);
        }
        Ok(())
    }
    /// Read the volume again after the replay, empty the journal, and note that it
    /// is done. Once the journal is empty, nothing but the superblock tells that
    /// something was `lost` with it, so that comes first.
    fn recovered(&mut self, log: &mut Log, next: usize, failed: bool, lost: bool) -> Result<()> {
        self.read_again()?;
        let sb = &mut self.disk.sb;
        if failed {
            let state = word(sb, 58) | 2;
            put(sb, 58, state);
        }
        if lost || failed {
            self.is_ours()?;
            self.write_marked()?;
        }
        self.empty(log, next)?;
        let incompat = self.disk.incompat() & !NEEDS_RECOVERY;
        put32(&mut self.disk.sb, 96, incompat);
        self.stamp();
        if lost {
            return self.write_marked();
        }
        self.write_superblock()?;
        settle(self.f)
    }
}

#[test]
fn a_descriptor_of_the_journal_is_read() {
    let mut log = Log {
        places: Vec::new(),
        head: Vec::new(),
        first: 1,
        end: 1024,
        fast: 0,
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
    // With checksums of version 2, two more bytes end each tag.
    log.sums = 2;
    let mut longer = vec![0; 1024];
    longer[12..24].copy_from_slice(&block[12..24]);
    longer[42..54].copy_from_slice(&block[40..52]);
    assert_eq!(log.tags(&longer).unwrap()[1], (501, 10, 0));
    log.sums = 0;
    // No tag is the last.
    assert!(log.tags(&[0; 1024]).is_none());
    assert_eq!((log.after(1000, 30), log.after(1023, 1)), (7, 1));
}
