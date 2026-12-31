//! Fast commits: what changed since the last transaction of the journal, as records of what
//! became of inodes, of names, and of the blocks of files. "Fast commits" in the kernel.org ext4
//! documentation of the journal says which records there are and what they mean. It leaves out
//! their numbers and fields, which were read from logs that Linux wrote on volumes made for that.
//!
//! What the records say is worked out in memory first: which inode, name, and blocks there are
//! at the end. Only then are blocks given back and taken, because a block can go from one file to
//! another in the same log.
use super::super::files::{is_directory, is_inline, mode, Use};
use super::super::htree::{NODE, ROOT};
use super::super::layout::*;
use super::super::*;
use super::inodes::kind;
use super::journal::Log;
use super::maps::Blocks;
use super::mend::Part;
use super::volume::Volume;
use super::{Halt, Problem};
use crate::crc::crc32c;
use std::collections::BTreeMap;
use std::ops::Range;

pub(in crate::admin) const ADD: usize = 1;
pub(in crate::admin) const CUT: usize = 2;
pub(in crate::admin) const MAKE: usize = 3;
pub(in crate::admin) const LINK: usize = 4;
pub(in crate::admin) const UNLINK: usize = 5;
pub(in crate::admin) const INODE: usize = 6;
pub(in crate::admin) const PAD: usize = 7;
pub(in crate::admin) const END: usize = 8;
pub(in crate::admin) const HEAD: usize = 9;

/// An extent of blocks that were never written has this much more for its length.
pub(in crate::admin) const UNWRITTEN: usize = 32768;
/// The index of a directory.
const INDEX: usize = 0x1000;
const FOLDS_CASE: usize = 0x4000_0000;
const ENCRYPTED: usize = 0x800;
const LARGE: usize = 1 << 31;

/// The records of a block: the kind, and what it says. They stop at the end of a commit, and
/// where one cannot be true. The answer also has the place behind the last one.
pub(in crate::admin) fn fields(block: &[u8]) -> (Vec<(usize, &[u8])>, usize) {
    let (mut at, mut found) = (0, Vec::new());
    while at + 4 <= block.len() {
        let kind = word(block, at);
        let least = match kind {
            ADD => 16,
            CUT => 12,
            MAKE | LINK | UNLINK => 9,
            INODE => 132,
            PAD => 0,
            END | HEAD => 8,
            _ => break,
        };
        let length = word(block, at + 2);
        let Some(value) = block.get(at + 4..at + 4 + length) else {
            break;
        };
        if length < least {
            break;
        }
        found.push((kind, value));
        at += 4 + length;
        if kind == END {
            break;
        }
    }
    (found, at)
}

pub(super) enum Record {
    /// These blocks of a file lie there from this block on, or are a hole.
    Range {
        n: usize,
        first: usize,
        count: usize,
        block: Option<(usize, bool)>,
    },
    /// A directory has this name for an inode, or has it no more.
    Name {
        above: usize,
        n: usize,
        name: Vec<u8>,
        there: bool,
    },
    Inode {
        n: usize,
        bytes: Vec<u8>,
    },
}
impl Record {
    fn of(kind: usize, value: &[u8]) -> Option<Self> {
        let n = long(value, 0);
        Some(match kind {
            ADD => {
                let count = word(value, 8);
                let unwritten = count > UNWRITTEN;
                Self::Range {
                    n,
                    first: long(value, 4),
                    count: count - if unwritten { UNWRITTEN } else { 0 },
                    block: Some((long(value, 12) | word(value, 10) << 32, unwritten)),
                }
            }
            CUT => Self::Range {
                n,
                first: long(value, 4),
                count: long(value, 8),
                block: None,
            },
            MAKE | LINK | UNLINK => Self::Name {
                above: n,
                n: long(value, 4),
                name: value[8..].to_vec(),
                there: kind != UNLINK,
            },
            INODE => Self::Inode {
                n,
                bytes: value[4..].to_vec(),
            },
            _ => return None,
        })
    }
}
pub(super) struct Commits {
    pub records: Vec<Record>,
    /// There are more behind some that cannot be read.
    pub damaged: bool,
}

/// What the records say cannot be true of this volume.
#[derive(Debug)]
struct Unfit;
impl std::fmt::Display for Unfit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the fast commits do not fit the volume")
    }
}
impl std::error::Error for Unfit {}
fn unfit() -> Error {
    Error::other(Unfit)
}
/// Whether the work ended because of what the records say, or of damage to the volume.
pub(super) fn is_unfit(e: &Error) -> bool {
    let own = |e: &Error| e.get_ref().is_some_and(|e| e.is::<Unfit>());
    own(e) || Fault::of(e).is_some() || e.kind() == io::ErrorKind::Other && Halt::of(e).is_none()
}

/// Which blocks of a file lie where: how many from one on, from which block, and whether they
/// were never written.
type Lay = BTreeMap<usize, (usize, usize, bool)>;

/// Take a range out of a file.
fn cut(lay: &mut Lay, range: Range<usize>) {
    let mut from = range.start;
    if let Some((&first, &(count, ..))) = lay.range(..range.start).next_back() {
        if first + count > range.start {
            from = first;
        }
    }
    let within: Vec<_> = lay.range(from..range.end).map(|(&k, &v)| (k, v)).collect();
    for (first, (count, block, unwritten)) in within {
        lay.remove(&first);
        if first < range.start {
            lay.insert(first, (range.start - first, block, unwritten));
        }
        let end = first + count;
        if end > range.end {
            let left = (end - range.end, block + range.end - first, unwritten);
            lay.insert(range.end, left);
        }
    }
}

/// An inode that the records speak of.
struct Side {
    /// As it is on the disk, where it is in use.
    was: Option<Vec<u8>>,
    /// The parts that lead to its blocks there.
    leads: Vec<Part>,
    old: Lay,
    /// As it is by the records so far, also when it lost its last name.
    inode: Option<Vec<u8>>,
    gone: bool,
    /// It is the file that has the number on the disk, and not a new one.
    same: bool,
    lay: Lay,
    /// The list of its blocks is made again even where they are the same.
    moved: bool,
    /// The records told all of it, and not only some of its names.
    told: bool,
}
impl Side {
    fn live(&self) -> Option<&Vec<u8>> {
        self.inode.as_ref().filter(|_| !self.gone)
    }
    fn changes(&self) -> bool {
        self.moved || !self.same || self.lay != self.old
    }
}
/// The names of a directory on the disk, and those that change: which inode they lead to.
struct Folder {
    before: BTreeMap<Vec<u8>, usize>,
    now: BTreeMap<Vec<u8>, Option<usize>>,
}
#[derive(Default)]
struct Work {
    sides: BTreeMap<usize, Side>,
    folders: BTreeMap<usize, Folder>,
    /// The volume needs a check for what the records do not say.
    unsure: bool,
}

impl Volume<'_> {
    /// Whether the blocks of an inode are listed in it, and not something else.
    fn has_list(&self, inode: &[u8]) -> bool {
        matches!(kind(inode), 1 | 2 | 7)
            && !is_inline(inode)
            && self.disk.fast_link(inode).is_none()
    }
    /// Read the fast commits that follow the last transaction, as many as are whole.
    pub(super) fn read_fast(&mut self, log: &Log, next: usize) -> Result<Option<Commits>> {
        let mut found = Commits {
            records: Vec::new(),
            damaged: false,
        };
        let (mut waiting, mut sum, mut lost) = (Vec::new(), 0, false);
        for i in 1..log.fast {
            let block = self.log_blocks(log.places[log.end + i], 1)?;
            let (fields, end) = fields(&block);
            if i == 1 {
                match fields.first() {
                    Some(&(HEAD, value)) if long(value, 4) == next => {
                        if long(value, 0) != 0 {
                            let text = "The fast commits of the journal have unknown features.";
                            self.hide(Problem::new(text).line().abort())?;
                            return Err(self.no_journal());
                        }
                    }
                    _ => return Ok(None),
                }
            }
            match fields.last() {
                Some(&(END, value)) => {
                    let tail = end - value.len() + 4;
                    let right = crc32c(sum, &block[..tail]) as usize == long(value, 4)
                        && long(value, 0) == next;
                    sum = 0;
                    if right && lost {
                        // Each is written once the one before it is whole.
                        found.damaged = true;
                        break;
                    }
                    if !lost {
                        waiting.extend(fields.iter().filter_map(|f| Record::of(f.0, f.1)));
                    }
                    if right {
                        found.records.append(&mut waiting);
                    }
                    lost |= !right;
                }
                // Less room than a record begins with can be left without one.
                Some(_) if end + 4 > block.len() => {
                    if !lost {
                        waiting.extend(fields.iter().filter_map(|f| Record::of(f.0, f.1)));
                    }
                    sum = crc32c(sum, &block);
                }
                _ => (lost, sum) = (true, 0),
            }
        }
        Ok((!found.records.is_empty() || found.damaged).then_some(found))
    }
    /// Work out what fast commits say. The answer is the blocks that change with it, and whether
    /// the volume is whole then as far as it was before.
    pub(super) fn do_fast(&mut self, records: &[Record]) -> Result<(Vec<(usize, Vec<u8>)>, bool)> {
        self.counted = true;
        self.learn_blocks()?;
        let mut work = Work::default();
        for record in records {
            self.follow_record(&mut work, record)?;
        }
        self.settle_fast(&mut work)?;
        if self.disk.restrict() & QUOTA != 0 {
            // The files of quota do not count this.
            work.unsure = true;
        }
        if !self.disk.copied.is_empty() || !self.blank.is_empty() {
            return Err(unfit());
        }
        let size = self.disk.size;
        for g in std::mem::take(&mut self.changed) {
            let at = self.disk.descriptor_offset(g);
            let mut block = self.block(at / size)?;
            let len = self.disk.desc;
            block[at % size..][..len].copy_from_slice(&self.table[g * len..][..len]);
            self.stage(at / size, block);
        }
        self.seal();
        let mut block = self.block(1024 / size)?;
        block[1024 % size..][..1024].copy_from_slice(&self.disk.sb);
        self.stage(1024 / size, block);
        let blocks = std::mem::take(&mut self.disk.staged).into_iter().collect();
        Ok((blocks, !work.unsure))
    }
    /// What is known of an inode so far.
    fn side<'w>(&mut self, work: &'w mut Work, n: usize) -> Result<&'w mut Side> {
        use std::collections::btree_map::Entry;
        let entry = match work.sides.entry(n) {
            Entry::Occupied(side) => return Ok(side.into_mut()),
            Entry::Vacant(entry) => entry,
        };
        if n > self.inodes() || n != 2 && n < self.first_inode() || self.is_kept(n) {
            return Err(unfit());
        }
        let mut side = Side {
            was: None,
            leads: Vec::new(),
            old: Lay::new(),
            inode: None,
            gone: false,
            same: false,
            lay: Lay::new(),
            moved: false,
            told: false,
        };
        if self.is_in_use(n)? {
            let inode = self.inode(n)?;
            self.disk.check_inode(n, &inode)?;
            if self.has_list(&inode) {
                // This is an error where the list is damaged, and `lead` leaves that part out.
                for run in self.disk.map(self.f, n, &inode)? {
                    if let Use::Data(first) = run.place {
                        side.old
                            .insert(first, (run.count, run.block, run.unwritten));
                    }
                }
                side.leads = self.lead(n, &inode)?;
                side.leads.retain(|part| part.first.is_none());
            }
            side.lay = side.old.clone();
            side.inode = Some(inode.clone());
            side.was = Some(inode);
            side.same = true;
        }
        Ok(entry.insert(side))
    }
    /// The names of a directory.
    fn folder_of<'w>(&mut self, work: &'w mut Work, n: usize) -> Result<&'w mut Folder> {
        if !work.folders.contains_key(&n) {
            let side = self.side(work, n)?;
            let inode = side.live().filter(|inode| is_directory(inode));
            let flags = long(inode.ok_or_else(unfit)?, 32);
            if flags & FOLDS_CASE != 0 && flags & ENCRYPTED != 0 {
                // Each entry has a hash behind its name, which needs the key.
                return Err(unfit());
            }
            let entries = self.disk.entries(self.f, n, false)?;
            let names = entries.into_iter().map(|e| (e.name, e.inode));
            let folder = Folder {
                before: names.collect(),
                now: BTreeMap::new(),
            };
            work.folders.insert(n, folder);
        }
        work.folders.get_mut(&n).ok_or_else(unfit)
    }
    fn follow_record(&mut self, work: &mut Work, record: &Record) -> Result<()> {
        match record {
            Record::Inode { n, bytes } => {
                let size = self.disk.inode_bytes();
                if bytes.len() < 128 || bytes.len() > size {
                    return Err(unfit());
                }
                let links = word(bytes, 26);
                let side = self.side(work, *n)?;
                // A number that was free between has another generation, and the file that had it
                // before has no name any more.
                let gone = side.gone;
                let is_it = |inode: &&Vec<u8>| {
                    (!gone || inode[100..104] == bytes[100..104])
                        && mode(inode) >> 12 == mode(bytes) >> 12
                };
                let old = side.inode.as_ref().filter(is_it).cloned();
                if links == 0 {
                    // Nobody has it open any more. One without a name before that is among the
                    // orphans, and goes with them.
                    let orphan = side.same && side.was.as_ref().is_some_and(|w| word(w, 26) == 0);
                    side.gone |= !orphan;
                    return Ok(());
                }
                side.gone = false;
                if old.is_none() {
                    (side.same, side.moved) = (false, false);
                    side.lay.clear();
                }
                let mut inode = old.clone().unwrap_or_else(|| vec![0; size]);
                inode[..bytes.len()].copy_from_slice(bytes);
                // The place of the next orphan.
                let next = old.as_ref().map_or(0, |old| long(old, 20));
                put32(&mut inode, 20, next);
                side.told = true;
                if self.has_list(&inode) {
                    // Only the other records say where the blocks lie: an index in this one can
                    // lead to blocks that were never written.
                    let extents = |inode: &[u8]| long(inode, 32) & 0x8_0000;
                    match old.filter(|old| self.has_list(old) && extents(old) == extents(bytes)) {
                        Some(old) => {
                            inode[40..100].copy_from_slice(&old[40..100]);
                            inode[28..32].copy_from_slice(&old[28..32]);
                        }
                        None => {
                            side.moved = true;
                            inode[40..100].fill(0);
                            if extents(bytes) != 0 {
                                put(&mut inode, 40, 0xf30a);
                                put(&mut inode, 44, 4);
                            }
                        }
                    }
                } else {
                    side.lay.clear();
                }
                side.inode = Some(inode);
            }
            &Record::Range {
                n,
                first,
                count,
                block,
            } => {
                let limits = self.disk.first..self.disk.blocks;
                let side = self.side(work, n)?;
                let inode = side.live().ok_or_else(unfit)?;
                if !self.has_list(inode) || is_directory(inode) {
                    return Err(unfit());
                }
                let range = first..first + count;
                match block {
                    Some((at, unwritten)) => {
                        let fits = count > 0
                            && range.end <= 1 << 32
                            && limits.contains(&at)
                            && at + count <= limits.end;
                        if !fits {
                            return Err(unfit());
                        }
                        cut(&mut side.lay, range);
                        side.lay.insert(first, (count, at, unwritten));
                    }
                    None => cut(&mut side.lay, range),
                }
            }
            Record::Name {
                above,
                n,
                name,
                there,
            } => {
                if name.len() > 255 || name.contains(&b'/') || name.contains(&0) {
                    return Err(unfit());
                }
                if matches!(&name[..], b"." | b"..") {
                    // The records do not name these, and a check puts them right.
                    work.unsure = true;
                    return Ok(());
                }
                let folder = self.folder_of(work, *above)?;
                let now = match folder.now.get(name) {
                    Some(now) => *now,
                    None => folder.before.get(name).copied(),
                };
                if *there && now != Some(*n) {
                    folder.now.insert(name.clone(), Some(*n));
                    if let Some(old) = now {
                        self.lose_name(work, old)?;
                    }
                    let side = self.side(work, *n)?;
                    let inode = side.inode.as_mut().filter(|_| !side.gone);
                    let inode = inode.ok_or_else(unfit)?;
                    if is_directory(inode) {
                        work.unsure = true;
                    } else {
                        // The record of the inode that follows has the right number.
                        let links = word(inode, 26);
                        put(inode, 26, (links + 1).min(65000));
                    }
                } else if !*there && now == Some(*n) {
                    folder.now.insert(name.clone(), None);
                    self.lose_name(work, *n)?;
                }
            }
        }
        Ok(())
    }
    /// Take a link from an inode, and the inode with the last one.
    fn lose_name(&mut self, work: &mut Work, n: usize) -> Result<()> {
        let side = self.side(work, n)?;
        let Some(inode) = side.inode.as_mut().filter(|_| !side.gone) else {
            return Ok(());
        };
        if is_directory(inode) {
            work.unsure = true;
            return Ok(());
        }
        let links = word(inode, 26).saturating_sub(1);
        put(inode, 26, links);
        side.gone = links == 0;
        Ok(())
    }
    /// Change the bitmaps, the inodes, and the directories.
    fn settle_fast(&mut self, work: &mut Work) -> Result<()> {
        let none = || Blocks::none(&self.disk);
        let (mut left, mut wanted) = (none(), none());
        let all = self.disk.first..self.disk.blocks;
        // What each file has at the end. No two have the same block.
        let mut parts: BTreeMap<usize, Vec<Part>> = BTreeMap::new();
        for (&n, side) in &work.sides {
            if side.live().is_none() || !side.changes() {
                continue;
            }
            let list = parts_of(&side.lay);
            for span in self.spans(&list) {
                let mut twice = false;
                wanted.claim(span.start, span.len(), |_| twice = true);
                if twice {
                    return Err(unfit());
                }
            }
            if side.same {
                for span in self.spans(&parts_of(&side.old)) {
                    left.claim(span.start, span.len(), |_| {});
                }
            }
            parts.insert(n, list);
        }
        for (&n, side) in &work.sides {
            let Some(was) = side.was.as_ref().filter(|_| side.gone || !side.same) else {
                continue;
            };
            let mut was = was.clone();
            put(&mut was, 26, 0);
            self.stage_inode(n, was)?;
            self.release_file(n, true)?;
        }
        // A block that a file keeps is not given back between.
        for run in left.within(all.clone()) {
            self.blocks.remove(run);
        }
        for run in wanted.within(all.clone()) {
            if self.blocks.within(run.clone()).first().is_some() {
                return Err(unfit());
            }
            self.blocks.claim(run.start, run.len(), |_| {});
        }
        for (from, others, used) in [(&left, &wanted, false), (&wanted, &left, true)] {
            for run in from.within(all.clone()) {
                for run in without(run, others) {
                    self.enter_all(run, used)?;
                }
            }
        }
        for (&n, side) in &work.sides {
            let Some(inode) = side.live() else { continue };
            if !side.same {
                self.use_inode(n, is_directory(inode))?;
            }
            if super::super::files::length(inode) >= LARGE {
                let features = self.disk.restrict() | LARGE_FILE;
                put32(&mut self.disk.sb, 100, features);
            }
            let changed = side.told || side.was.as_ref() != Some(inode);
            if changed {
                self.stage_inode(n, inode.clone())?;
            }
        }
        // All blocks that files have are known by now, so that what is taken is free.
        for (n, list) in parts {
            let Some(side) = work.sides.get_mut(&n) else {
                continue;
            };
            if side.live().is_some_and(|inode| self.has_list(inode)) {
                self.near = self.disk.span((n - 1) / self.disk.ipg).start;
                let pool = match side.same {
                    true => std::mem::take(&mut side.leads),
                    false => Vec::new(),
                };
                for at in self.remake(n, &list, pool, true)? {
                    self.release(at)?;
                }
            }
        }
        for (dir, folder) in std::mem::take(&mut work.folders) {
            let mut gone = BTreeMap::new();
            let mut new = Vec::new();
            for (name, now) in &folder.now {
                let before = folder.before.get(name).copied();
                if *now == before {
                    continue;
                }
                if let Some(before) = before {
                    gone.insert(name.clone(), before);
                }
                if let Some(n) = *now {
                    let inode = work.sides.get(&n).and_then(Side::live);
                    new.push((&name[..], n, kind(inode.ok_or_else(unfit)?)));
                }
            }
            self.rename_in(dir, &gone, &new)?;
        }
        Ok(())
    }
    /// Take names out of a directory, and give it others.
    fn rename_in(
        &mut self,
        dir: usize,
        gone: &BTreeMap<Vec<u8>, usize>,
        new: &[(&[u8], usize, u8)],
    ) -> Result<()> {
        let inode = self.inode(dir)?;
        let seed = self.seed(dir, &inode);
        let blocks = self.data_blocks(&inode, dir)?;
        let mut left = gone.len();
        for &at in &blocks {
            if left == 0 {
                break;
            }
            let mut b = self.block(at)?;
            let (mut i, mut before, mut changed) = (0, None, false);
            while let Some((n, length, len)) = super::folders::entry(&b, i) {
                if n != 0 && gone.get(&b[i + 8..i + 8 + len]) == Some(&n) {
                    left -= 1;
                    changed = true;
                    if let Some(before) = before {
                        // The entry before it gets its room.
                        put(&mut b, before + 4, (i + length - before) & 0xffff);
                        i += length;
                        continue;
                    }
                    put32(&mut b, i, 0);
                }
                before = Some(i);
                i += length;
            }
            if changed {
                self.stage_page(at, b, seed)?;
            }
        }
        if left > 0 {
            return Err(unfit());
        }
        let indexed = long(&inode, 32) & INDEX != 0;
        let mut rest = Vec::new();
        for name in new {
            if !indexed || !self.add_hashed(&inode, seed, &blocks, name)? {
                rest.push(*name);
            }
        }
        if rest.is_empty() {
            return Ok(());
        }
        if !self.add_entries(dir, &rest)? {
            return Err(unfit());
        }
        let inode = self.inode(dir)?;
        if self.disk.compat() & INDEXES != 0
            && (indexed || self.data_blocks(&inode, dir)?.len() > blocks.len())
        {
            self.pack_folder(dir)?;
        }
        Ok(())
    }
    /// Add an entry to the block that the index of a directory leads to for its name. The answer
    /// is no where that has no room.
    fn add_hashed(
        &mut self,
        inode: &[u8],
        seed: u32,
        blocks: &[usize],
        name: &(&[u8], usize, u8),
    ) -> Result<bool> {
        let folds = long(inode, 32) & FOLDS_CASE != 0;
        let mut place = *blocks.first().ok_or_else(unfit)?;
        let mut b = self.block(place)?;
        let kind = self.hash_kind(inode, b[28]);
        let Some((hash, _)) = kind.and_then(|kind| self.hash_of(kind, name.0, folds)) else {
            return Ok(false);
        };
        let mut at = ROOT;
        for _ in 0..=b[30].min(3) {
            let count = word(&b, at + 2);
            if count == 0 || count > (b.len() - at) / 8 {
                return Err(unfit());
            }
            // The first hash is where the count is.
            let next = (1..count).find(|i| long(&b, at + 8 * i) > hash as usize);
            let lead = at + 8 * (next.unwrap_or(count) - 1);
            let number = long(&b, lead + 4) & 0x0fff_ffff;
            place = *blocks.get(number).ok_or_else(unfit)?;
            b = self.block(place)?;
            at = NODE;
        }
        let end = b.len() - if self.disk.has_sums() { 12 } else { 0 };
        if self.fill_page(&mut b[..end], &[*name]) == 0 {
            return Ok(false);
        }
        self.stage_page(place, b, seed)?;
        Ok(true)
    }
    /// Have the bitmaps say of blocks in any groups that they are in use, or free.
    fn enter_all(&mut self, run: Range<usize>, used: bool) -> Result<()> {
        let mut at = run.start;
        while at < run.end {
            let g = (at - self.disk.first) / self.disk.per;
            let end = run.end.min(self.disk.span(g).end);
            self.enter(at..end, used)?;
            at = end;
        }
        Ok(())
    }
}
/// The parts of a range that these do not have.
fn without(range: Range<usize>, others: &Blocks) -> Vec<Range<usize>> {
    let mut at = range.start;
    let mut found = Vec::new();
    for other in others.within(range.clone()) {
        found.push(at..other.start);
        at = other.end;
    }
    found.push(at..range.end);
    found.retain(|run| !run.is_empty());
    found
}
fn parts_of(lay: &Lay) -> Vec<Part> {
    let part = |(&first, &(count, block, unwritten)): (&usize, &(usize, usize, bool))| Part {
        first: Some(first),
        block,
        count,
        unwritten,
        leads: None,
    };
    lay.iter().map(part).collect()
}
