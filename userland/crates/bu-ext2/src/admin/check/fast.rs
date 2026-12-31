//! Fast commits: what changed since the last transaction of the journal, as records of what
//! became of inodes, of names, and of the blocks of files. "Fast commits" in the kernel.org ext4
//! documentation of the journal says which records there are and what they mean. It leaves out
//! their numbers and fields, which were read from logs that Linux wrote on volumes made for that.
//!
//! What the records say is worked out in memory first: they are followed in their order, and
//! which inode, names, and blocks there are is asked at the end, and not before. Only then are
//! blocks given back and taken, because a block can go from one file to another in the same log.
//! The whole volume is checked after that.
use super::super::files::{is_directory, is_inline, length, mode, Use};
use super::super::htree::{NODE, ROOT};
use super::super::layout::*;
use super::super::*;
use super::inodes::kind;
use super::journal::{Log, HELD};
use super::maps::Blocks;
use super::mend::Part;
use super::orphans::List;
use super::volume::Volume;
use super::{Halt, Problem};
use crate::crc::crc32c;
use std::collections::{BTreeMap, BTreeSet};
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
const EXTENT_LIST: usize = 0x8_0000;
/// The names are in the inode.
const INLINE: usize = 0x1000_0000;
const FOLDS_CASE: usize = 0x4000_0000;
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

enum Record {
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
        /// One of MAKE, LINK, and UNLINK.
        what: usize,
    },
    Inode {
        n: usize,
        bytes: Vec<u8>,
    },
}
impl Record {
    fn of(kind: usize, value: &[u8]) -> Option<Self> {
        // The others can be shorter than a number.
        let n = match kind {
            ADD..=INODE => long(value, 0),
            _ => return None,
        };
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
                what: kind,
            },
            _ => Self::Inode {
                n,
                bytes: value[4..].to_vec(),
            },
        })
    }
}
/// What fast commits say, and how far they go.
pub(super) struct Commits {
    /// The last block of the area that belongs to a whole commit.
    pub last: usize,
    /// There are more behind some that cannot be read.
    pub damaged: bool,
}
/// What becomes of the volume with them.
pub(super) struct Changes {
    pub blocks: Vec<(usize, Vec<u8>)>,
    /// How many records were passed over because they cannot be true.
    pub passed: usize,
    /// What is said of the orphans.
    pub notes: Vec<String>,
}

/// What a record says cannot be true of this volume.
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
/// The same of one record: from which one on, how many, and where, or nowhere.
type Run = (usize, usize, Option<(usize, bool)>);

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
fn put_run(lay: &mut Lay, (first, count, block): Run) {
    cut(lay, first..first + count);
    if let Some((at, unwritten)) = block {
        lay.insert(first, (count, at, unwritten));
    }
}

/// An inode that the records speak of: how it is on the disk, and the last that they say of it.
/// What becomes of it is settled once all of them are read.
struct Side {
    /// As it is on the disk, where it is in use.
    was: Option<Vec<u8>>,
    /// The parts that lead to its blocks there.
    leads: Vec<Part>,
    old: Lay,
    /// It is the file that has the number on the disk, and not a new one.
    same: bool,
    /// The last record of the inode.
    told: Option<Vec<u8>>,
    lay: Lay,
    /// The ranges since that record in the commit with this number: those of a file that is
    /// made without a name come before it.
    recent: (usize, Vec<Run>),
    /// How many names it has. What a directory has in itself does not count.
    names: isize,
    /// It had no name at some time since that record, so the number can have another file.
    doubt: bool,
    /// A record that would give it a name was left out, so that having none says nothing.
    kept: bool,
    /// The list of its blocks is made again even where they are the same.
    moved: bool,
    /// As it is at the end. A file without a name goes: nobody has it open any more.
    last: Option<Vec<u8>>,
}
impl Side {
    fn folder(&self) -> Option<&Vec<u8>> {
        self.last.as_ref().filter(|inode| is_directory(inode))
    }
    fn changes(&self) -> bool {
        self.moved || !self.same || self.lay != self.old
    }
    /// Its blocks are those of the volume, and stay.
    fn stays(&self) -> bool {
        self.same && self.last.is_some()
    }
}
/// The names that change in each directory: which inode they led to, and lead to now.
type Names = BTreeMap<usize, Vec<(Vec<u8>, Option<usize>, Option<usize>)>>;
/// The names of a directory on the disk, and those that change: which inode they lead to.
struct Folder {
    before: BTreeMap<Vec<u8>, usize>,
    now: BTreeMap<Vec<u8>, Option<usize>>,
}
#[derive(Default)]
struct Work {
    sides: BTreeMap<usize, Side>,
    folders: BTreeMap<usize, Folder>,
    /// The inodes that the volume lists as orphans, unless that list is damaged.
    orphans: Option<BTreeSet<usize>>,
    passed: usize,
    /// The number of the commit.
    turn: usize,
    /// About how many bytes all of this takes.
    held: usize,
}

impl Volume<'_> {
    /// Whether the blocks of an inode are listed in it, and not something else.
    fn has_list(&self, inode: &[u8]) -> bool {
        matches!(kind(inode), 1 | 2 | 7)
            && !is_inline(inode)
            && self.disk.fast_link(inode).is_none()
    }
    /// Look which fast commits follow the last transaction, as many as are whole.
    pub(super) fn find_fast(&mut self, log: &Log, next: usize) -> Result<Option<Commits>> {
        let mut found = Commits {
            last: 0,
            damaged: false,
        };
        // A few bytes at the end of a block can be too little for a record. Nothing says whether
        // the checksum has them, so there is one with them, and one without.
        let (mut sums, mut lost) = ([0; 2], false);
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
                    let tail = &block[..end - value.len() + 4];
                    let fits = |&sum: &u32| crc32c(sum, tail) as usize == long(value, 4);
                    let right = sums.iter().any(fits) && long(value, 0) == next;
                    sums = [0; 2];
                    if right && lost {
                        // Each is written once the one before it is whole.
                        found.damaged = true;
                        break;
                    }
                    if right {
                        found.last = i;
                    }
                    lost |= !right;
                }
                // Less room than a record begins with can be left without one.
                Some(_) if end + 4 > block.len() => {
                    sums = [crc32c(sums[0], &block), crc32c(sums[1], &block[..end])];
                }
                _ => (lost, sums) = (true, [0; 2]),
            }
        }
        Ok((found.last > 0 || found.damaged).then_some(found))
    }
    /// Work out what fast commits say. A record that cannot be true is passed over, with what
    /// hangs on it. The orphans are dealt with as well, or only those that the records speak of.
    pub(super) fn do_fast(&mut self, log: &Log, last: usize, all: bool) -> Result<Changes> {
        self.counted = true;
        let mut work = Work {
            orphans: self.listed()?,
            ..Work::default()
        };
        work.held = 64 * work.orphans.as_ref().map_or(0, BTreeSet::len);
        for i in 1..=last {
            let block = self.log_blocks(log.places[log.end + i], 1)?;
            for (kind, value) in fields(&block).0 {
                work.turn += usize::from(kind == END);
                let Some(record) = Record::of(kind, value) else {
                    continue;
                };
                // Which inode would get a name from it.
                let named = match record {
                    Record::Name { n, what, .. } if what != UNLINK => Some(n),
                    _ => None,
                };
                match self.follow_record(&mut work, record) {
                    Err(e) if is_unfit(&e) => {
                        work.passed += 1;
                        match named.map(|n| self.side(&mut work, n)) {
                            Some(Ok(side)) => side.kept = true,
                            Some(Err(e)) if !is_unfit(&e) => return Err(e),
                            _ => {}
                        }
                    }
                    done => done?,
                }
                self.afford(&work)?;
            }
        }
        let notes = self.settle_fast(&mut work, all)?;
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
            self.afford(&work)?;
        }
        // The whole volume is checked after this. The mark for that comes with the changes, so
        // that the next start knows of it when this one is cut short.
        let state = word(&self.disk.sb, 58);
        put(&mut self.disk.sb, 58, state & !1 | 2);
        self.seal();
        let mut block = self.block(1024 / size)?;
        block[1024 % size..][..1024].copy_from_slice(&self.disk.sb);
        self.stage(1024 / size, block);
        Ok(Changes {
            blocks: std::mem::take(&mut self.disk.staged).into_iter().collect(),
            passed: work.passed,
            notes,
        })
    }
    /// An error where all this takes more memory than it may. A block that changes is held
    /// twice, as the transaction has a copy of it.
    fn afford(&self, work: &Work) -> Result<()> {
        match work.held + 2 * self.disk.staged.len() * self.disk.size > HELD {
            true => Err(unfit()),
            false => Ok(()),
        }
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
            same: false,
            told: None,
            lay: Lay::new(),
            recent: (0, Vec::new()),
            names: 0,
            doubt: true,
            kept: false,
            moved: false,
            last: None,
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
            let links = word(&inode, 26);
            if links > 0 && kind(&inode) == 1 && work.orphans.iter().any(|all| all.contains(&n)) {
                // Its end was being cut off, which comes before all that the records say.
                let end = length(&inode).div_ceil(self.disk.size);
                cut(&mut side.lay, end..usize::MAX);
            }
            side.names = match is_directory(&inode) {
                true => links.min(1) as isize,
                false => links as isize,
            };
            side.doubt = links == 0;
            side.was = Some(inode);
            side.same = true;
        }
        work.held += 1024 + 128 * (side.old.len() + side.leads.len());
        Ok(entry.insert(side))
    }
    /// The names of a directory. One that is not on the disk begins without any, also where the
    /// records did not tell its inode, because it is gone already, or where a file had the
    /// number.
    fn folder_of<'w>(&mut self, work: &'w mut Work, n: usize) -> Result<&'w mut Folder> {
        if !work.folders.contains_key(&n) {
            let side = self.side(work, n)?;
            let was = side.was.as_ref().filter(|_| side.same);
            let was = was.filter(|inode| is_directory(inode));
            let (there, folds) = (was.is_some(), was.is_some_and(|inode| folds(inode)));
            let blocks: usize = side.old.values().map(|run| run.0).sum();
            if folds {
                return Err(self.no_folding()?);
            }
            let mut before = BTreeMap::new();
            work.held += blocks * self.disk.size;
            self.afford(work)?;
            if there {
                let entries = self.disk.entries(self.f, n, false)?.into_iter();
                // A name can still stand where the first entry of a block was.
                let entries = entries.filter(|e| e.inode != 0);
                before = entries.map(|e| (e.name, e.inode)).collect();
            }
            work.held += before.keys().map(|name| 96 + name.len()).sum::<usize>();
            let now = BTreeMap::new();
            work.folders.insert(n, Folder { before, now });
        }
        work.folders.get_mut(&n).ok_or_else(unfit)
    }
    /// A record has a name as it was typed, and the directory can have it with other letters.
    /// Which of them are the same is known here of ASCII alone.
    fn no_folding(&mut self) -> Result<Error> {
        self.told(
            "The fast commits of the journal change a directory that ignores case, which is not \
             done here. Mount the filesystem with Linux, which replays them, and unmount it.",
        )?;
        Ok(self.no_journal())
    }
    fn follow_record(&mut self, work: &mut Work, record: Record) -> Result<()> {
        let turn = work.turn;
        match record {
            Record::Inode { n, bytes } => {
                if bytes.len() < 128 || bytes.len() > self.disk.inode_bytes() {
                    return Err(unfit());
                }
                if is_directory(&bytes) && folds(&bytes) {
                    return Err(self.no_folding()?);
                }
                let side = self.side(work, n)?;
                // A number that was free between has another generation.
                let is_it = |inode: &Vec<u8>| {
                    (!side.doubt || inode[100..104] == bytes[100..104])
                        && mode(inode) >> 12 == mode(&bytes) >> 12
                };
                if !side.told.as_ref().or(side.was.as_ref()).is_some_and(is_it) {
                    side.same = false;
                    side.lay.clear();
                    if side.recent.0 == turn {
                        for run in &side.recent.1 {
                            put_run(&mut side.lay, *run);
                        }
                    }
                }
                side.recent.1.clear();
                side.doubt = side.names <= 0;
                side.told = Some(bytes);
            }
            Record::Range {
                n,
                first,
                count,
                block,
            } => {
                let limits = self.disk.first..self.disk.blocks;
                let side = self.side(work, n)?;
                let end = first + count;
                let fits = |(at, _)| limits.contains(&at) && at + count <= limits.end;
                if count == 0 || block.is_some_and(|at| end > 1 << 32 || !fits(at)) {
                    return Err(unfit());
                }
                if side.recent.0 != turn {
                    side.recent = (turn, Vec::new());
                }
                let run = (first, count, block);
                side.recent.1.push(run);
                put_run(&mut side.lay, run);
                work.held += 128;
            }
            Record::Name {
                above,
                n,
                name,
                what,
            } => {
                if name.len() > 255 || name.contains(&b'/') || name.contains(&0) {
                    return Err(unfit());
                }
                if matches!(&name[..], b"." | b"..") {
                    // The records do not name these, and the check puts them right.
                    return Ok(());
                }
                self.side(work, n)?;
                work.held += 96 + name.len();
                let folder = self.folder_of(work, above)?;
                let now = match folder.now.get(&name) {
                    Some(now) => *now,
                    None => folder.before.get(&name).copied(),
                };
                if (what == UNLINK) != (now == Some(n)) {
                    // The name is gone already, or there.
                    return Ok(());
                }
                if let Some(old) = now {
                    let side = self.side(work, old)?;
                    side.names -= 1;
                    side.doubt |= side.names <= 0;
                }
                let new = (what != UNLINK).then_some(n);
                if new.is_some() {
                    self.side(work, n)?.names += 1;
                }
                self.folder_of(work, above)?.now.insert(name, new);
            }
        }
        Ok(())
    }
    /// The inodes that the volume lists as orphans, or nothing where that list is damaged. One
    /// that is there twice is damage, so no list is longer than there are inodes.
    fn listed(&mut self) -> Result<Option<BTreeSet<usize>>> {
        match self.collect_orphans() {
            Err(e) if is_unfit(&e) => Ok(None),
            all => all.map(Some),
        }
    }
    fn collect_orphans(&mut self) -> Result<BTreeSet<usize>> {
        let mut all = BTreeSet::new();
        let limits = self.first_inode()..self.inodes() + 1;
        let mut add = |n: usize| {
            let fits = limits.contains(&n) && all.len() < HELD / 64 && all.insert(n);
            fits.then_some(()).ok_or_else(unfit)
        };
        let mut next = long(&self.disk.sb, 0xe8);
        while next != 0 {
            add(next)?;
            next = long(&self.inode(next)?, 20);
        }
        let present = self.disk.restrict() & ORPHANS != 0;
        if let Some(n) = self.orphan_file().filter(|_| present) {
            let inode = self.inode(n)?;
            for run in self.disk.map(self.f, n, &inode)? {
                let Use::Data(_) = run.place else { continue };
                for at in run.block..run.block + run.count {
                    let List::Sound(list) = self.orphan_list(n, &inode, at)? else {
                        return Err(unfit());
                    };
                    list.into_iter().try_for_each(&mut add)?;
                }
            }
        }
        Ok(all)
    }
    /// What an inode is at the end, by the last record of it and by its names. The answer says
    /// whether it has blocks that cannot be true of it.
    fn end_side(&self, side: &mut Side) -> bool {
        let was = side.was.clone().filter(|_| side.same);
        if side.names <= 0 && !side.kept || was.is_none() && side.told.is_none() {
            return false;
        }
        let mut inode = was
            .clone()
            .unwrap_or_else(|| vec![0; self.disk.inode_bytes()]);
        if let Some(told) = &side.told {
            inode[..told.len()].copy_from_slice(told);
        }
        // It is no orphan any more.
        put32(&mut inode, 20, 0);
        let mut odd = false;
        if is_directory(&inode) {
            // What the records say of a directory is its names. It has the blocks for them that
            // it had on the disk, and gets more later, and its links are counted with them.
            put(&mut inode, 26, 2);
            if let Some(was) = &was {
                let form = INDEX | EXTENT_LIST | INLINE;
                let flags = long(&inode, 32) & !form | long(was, 32) & form;
                put32(&mut inode, 32, flags);
                for part in [4..8, 26..32, 40..100, 108..112] {
                    inode[part.clone()].copy_from_slice(&was[part]);
                }
            }
            side.lay = side.old.clone();
        } else {
            put(&mut inode, 26, side.names.clamp(1, 65000) as usize);
            if self.has_list(&inode) {
                // Only the other records say where the blocks lie: an index in this one can lead
                // to blocks that were never written.
                let extents = long(&inode, 32) & EXTENT_LIST;
                let alike =
                    |was: &&Vec<u8>| self.has_list(was) && long(was, 32) & EXTENT_LIST == extents;
                if let Some(was) = was.as_ref().filter(alike) {
                    inode[40..100].copy_from_slice(&was[40..100]);
                    inode[28..32].copy_from_slice(&was[28..32]);
                } else {
                    side.moved = true;
                    inode[40..100].fill(0);
                    if extents != 0 {
                        put(&mut inode, 40, 0xf30a);
                        put(&mut inode, 44, 4);
                    }
                }
            } else {
                odd = !side.lay.is_empty();
                side.lay.clear();
            }
        }
        side.last = Some(inode);
        odd
    }
    /// The names that change in each directory, with what they led to and lead to now, and the
    /// directory above each inode with a new one. One that would lead to nothing is passed over.
    fn settle_names(&self, work: &mut Work) -> (Names, BTreeMap<usize, usize>) {
        let (mut names, mut above) = (Names::new(), BTreeMap::new());
        for (dir, folder) in std::mem::take(&mut work.folders) {
            let Some(side) = work.sides.get(&dir) else {
                continue;
            };
            let (stays, same) = (side.folder().is_some(), side.same);
            let mut changes = Vec::new();
            for (name, new) in folder.now {
                // What a directory had that had the number went with it.
                let before = folder.before.get(&name).copied().filter(|_| same);
                let side = |n: &usize| work.sides.get(n).filter(|_| stays);
                let now = new.filter(|n| side(n).is_some_and(|side| side.last.is_some()));
                work.passed += usize::from(now != new);
                // A new file with the number and the name of an old one can be of another type.
                let same = |n: &usize| side(n).is_some_and(|side| side.same);
                if now == before && now.as_ref().is_none_or(same) {
                    continue;
                }
                if let Some(n) = now {
                    above.insert(n, dir);
                }
                changes.push((name, before, now));
            }
            if stays && !changes.is_empty() {
                names.insert(dir, changes);
            }
        }
        (names, above)
    }
    /// Free the orphans that no record speaks of, as a file that was closed since can have given
    /// its blocks to another one. When one of them cannot be dealt with, all are left to the
    /// check.
    fn settle_others(&mut self, work: &Work) -> Result<Vec<String>> {
        let mut said = Vec::new();
        let Some(orphans) = &work.orphans else {
            return Ok(said);
        };
        let others = orphans.iter().filter(|n| !work.sides.contains_key(n));
        let others: BTreeSet<usize> = others.copied().collect();
        let (table, changed) = (self.table.clone(), self.changed.clone());
        let sb = self.disk.sb.clone();
        match self.settle_orphans(Some(&others), &mut said) {
            Ok(true) => return Ok(said),
            Err(e) if !is_unfit(&e) => return Err(e),
            _ => {}
        }
        // Nothing was staged before.
        self.disk.staged.clear();
        (self.table, self.changed, self.disk.sb) = (table, changed, sb);
        Ok(Vec::new())
    }
    /// Leave out what a file would have of blocks that something else has.
    fn unshared(&mut self, lay: &mut Lay) -> usize {
        let mut spans = self.spans(&parts_of(lay));
        let is_free = |blocks: &Blocks, span: &Range<usize>| blocks.within(span.clone()).is_empty();
        let before = lay.len();
        if !spans.iter().all(|span| is_free(&self.blocks, span)) {
            lay.retain(|&first, &mut run| {
                let part = Lay::from([(first, run)]);
                let spans = self.spans(&parts_of(&part));
                spans.iter().all(|span| is_free(&self.blocks, span))
            });
            spans = self.spans(&parts_of(lay));
        }
        spans.retain(|span| !span.is_empty());
        spans.sort_unstable_by_key(|span| span.start);
        if spans.windows(2).any(|two| two[0].end > two[1].start) {
            lay.clear();
        }
        before - lay.len()
    }
    /// Change the bitmaps, the inodes, and the directories. The answer is what is said of the
    /// orphans.
    fn settle_fast(&mut self, work: &mut Work, all: bool) -> Result<Vec<String>> {
        for side in work.sides.values_mut() {
            work.passed += usize::from(self.end_side(side));
        }
        let (names, above) = self.settle_names(work);
        // What goes comes first, so that others can have its blocks.
        let notes = match all {
            true => self.settle_others(work)?,
            false => Vec::new(),
        };
        for (&n, side) in &work.sides {
            if let Some(mut was) = side.was.clone().filter(|_| !side.stays()) {
                put(&mut was, 26, 0);
                self.stage_inode(n, was)?;
                self.release_file(n, false)?;
                self.afford(work)?;
            }
        }
        self.learn_blocks()?;
        let none = || Blocks::none(&self.disk);
        let (mut left, mut wanted) = (none(), none());
        let every = self.disk.first..self.disk.blocks;
        for side in work.sides.values() {
            if side.stays() && side.changes() {
                for span in self.spans(&parts_of(&side.old)) {
                    left.claim(span.start, span.len(), |_| {});
                }
            }
        }
        // A block that a file keeps is not given back between.
        for run in left.within(every.clone()) {
            self.blocks.remove(run);
        }
        // What each file has at the end. No two have the same block.
        let mut parts: BTreeMap<usize, Vec<Part>> = BTreeMap::new();
        for (&n, side) in &mut work.sides {
            let Some(inode) = &side.last else { continue };
            if is_directory(inode) || !side.changes() {
                continue;
            }
            work.passed += self.unshared(&mut side.lay);
            let list = parts_of(&side.lay);
            for span in self.spans(&list) {
                wanted.claim(span.start, span.len(), |_| {});
                self.blocks.claim(span.start, span.len(), |_| {});
            }
            parts.insert(n, list);
        }
        for (from, others, used) in [(&left, &wanted, false), (&wanted, &left, true)] {
            for run in from.within(every.clone()) {
                for run in without(run, others) {
                    self.enter_all(run, used)?;
                }
            }
            self.afford(work)?;
        }
        for (dir, changes) in &names {
            let side = |n: &usize| work.sides.get(n);
            let is_new = |n: &usize| side(n).is_some_and(|side| side.folder().is_some());
            let was = |n: &usize| side(n).and_then(|side| side.was.as_ref());
            let is_old = |n: &usize| was(n).is_some_and(|inode| is_directory(inode));
            let new = changes
                .iter()
                .filter(|name| name.2.as_ref().is_some_and(is_new));
            let old = changes
                .iter()
                .filter(|name| name.1.as_ref().is_some_and(is_old));
            let (new, old) = (new.count(), old.count());
            let side = work.sides.get_mut(dir).ok_or_else(unfit)?;
            let Some(inode) = &mut side.last else {
                continue;
            };
            // One says that there are too many to count.
            let links = word(inode, 26);
            if links > 1 {
                put(inode, 26, (links + new).saturating_sub(old).clamp(2, 65000));
            }
        }
        for (&n, side) in &work.sides {
            let Some(inode) = &side.last else { continue };
            if !side.same {
                self.use_inode(n, is_directory(inode))?;
            }
            if length(inode) >= LARGE {
                let features = self.disk.restrict() | LARGE_FILE;
                put32(&mut self.disk.sb, 100, features);
            }
            if side.was.as_ref() != Some(inode) {
                self.stage_inode(n, inode.clone())?;
            }
            self.afford(work)?;
        }
        // All blocks that files have are known by now, so that what is taken is free.
        for (n, list) in parts {
            let Some(side) = work.sides.get_mut(&n) else {
                continue;
            };
            self.near = self.disk.span((n - 1) / self.disk.ipg).start;
            let pool = match side.same {
                true => std::mem::take(&mut side.leads),
                false => Vec::new(),
            };
            let rest = match side.last.as_ref().is_some_and(|inode| self.has_list(inode)) {
                true => self.remake(n, &list, pool, true)?,
                false => pool.iter().map(|part| part.block).collect(),
            };
            for at in rest {
                self.release(at)?;
            }
            self.afford(work)?;
        }
        for (&n, side) in &work.sides {
            if let Some(inode) = side.folder().filter(|_| !side.same) {
                let above = above.get(&n).copied().unwrap_or(2);
                self.begin_folder(n, inode.clone(), above)?;
                self.afford(work)?;
            }
        }
        for (dir, changes) in names {
            let mut gone = BTreeMap::new();
            let mut new = Vec::new();
            for (name, before, now) in &changes {
                if let Some(before) = *before {
                    gone.insert(name.clone(), before);
                }
                if let Some(n) = *now {
                    let inode = work.sides.get(&n).and_then(|side| side.last.as_ref());
                    new.push((&name[..], n, kind(inode.ok_or_else(unfit)?)));
                }
            }
            self.rename_in(dir, &gone, &new)?;
            self.afford(work)?;
        }
        Ok(notes)
    }
    /// Give a new directory its first block.
    fn begin_folder(&mut self, n: usize, mut inode: Vec<u8>, above: usize) -> Result<()> {
        self.near = self.disk.span((n - 1) / self.disk.ipg).start;
        let mut flags = long(&inode, 32) & !(INDEX | INLINE | EXTENT_LIST);
        inode[40..100].fill(0);
        if self.disk.incompat() & EXTENTS != 0 {
            flags |= EXTENT_LIST;
            put(&mut inode, 40, 0xf30a);
            put(&mut inode, 44, 4);
        }
        put32(&mut inode, 32, flags);
        put32(&mut inode, 4, self.disk.size);
        put32(&mut inode, 108, 0);
        let at = self.fresh_low(1)?.start;
        self.empty_folder(n, at, above, &inode)?;
        self.stage_inode(n, inode)?;
        let first = Lay::from([(0, (1, at, false))]);
        self.remake(n, &parts_of(&first), Vec::new(), true)?;
        Ok(())
    }
    /// Take names out of a directory, and give it others.
    fn rename_in(
        &mut self,
        dir: usize,
        gone: &BTreeMap<Vec<u8>, usize>,
        new: &[(&[u8], usize, u8)],
    ) -> Result<()> {
        let mut inode = self.inode(dir)?;
        if is_inline(&inode) && !gone.is_empty() {
            let page = self.inline_page(dir)?;
            self.expand(dir, &page)?;
            inode = self.inode(dir)?;
        }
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
                    // A damaged block can have the same entry twice.
                    left = left.saturating_sub(1);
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
fn folds(inode: &[u8]) -> bool {
    long(inode, 32) & FOLDS_CASE != 0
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

/// Four bytes can be left at the end of a block, and are a record without anything in it.
#[test]
fn a_record_can_be_empty() {
    let mut block = vec![0; 64];
    put(&mut block, 0, HEAD);
    put(&mut block, 2, 52);
    put(&mut block, 56, PAD);
    put(&mut block, 60, PAD);
    let (found, end) = fields(&block);
    assert_eq!((found.len(), end), (3, 64));
    assert!(found
        .iter()
        .all(|(kind, value)| Record::of(*kind, value).is_none()));
}
