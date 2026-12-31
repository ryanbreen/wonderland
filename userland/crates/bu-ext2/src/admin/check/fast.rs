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
use super::journal::{Log, HELD};
use super::maps::Blocks;
use super::mend::Part;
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
    /// The volume is as whole as it was before, and needs no check.
    pub sure: bool,
    /// How many records were passed over because they cannot be true.
    pub passed: usize,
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

/// An inode that the records speak of.
struct Side {
    /// As it is on the disk, where it is in use.
    was: Option<Vec<u8>>,
    /// The parts that lead to its blocks there.
    leads: Vec<Part>,
    old: Lay,
    /// As it is by the records so far, also when it has no name.
    inode: Option<Vec<u8>>,
    /// It has no name now. Nobody has it open any more, so it goes, unless it gets one.
    gone: bool,
    /// It had no name at some time since its last record, so the number can have another file.
    doubt: bool,
    /// It is the file that has the number on the disk, and not a new one.
    same: bool,
    lay: Lay,
    /// The ranges since the last record of the inode in the commit with this number: those of a
    /// file that is made without a name come before it.
    recent: (usize, Vec<Run>),
    /// The list of its blocks is made again even where they are the same.
    moved: bool,
    /// The commit with the last record of the inode, which tells it as it is at the end of that.
    told: Option<usize>,
    /// How many links came behind that in the same commit, which it counts already.
    ahead: usize,
    /// How many names a directory has.
    names: usize,
}
impl Side {
    fn live(&self) -> Option<&Vec<u8>> {
        self.inode.as_ref().filter(|_| !self.gone)
    }
    fn folder(&self) -> Option<&Vec<u8>> {
        self.live().filter(|inode| is_directory(inode))
    }
    fn changes(&self) -> bool {
        self.moved || !self.same || self.lay != self.old
    }
    /// Its blocks are those of the volume, and stay.
    fn stays(&self) -> bool {
        self.same && self.live().is_some()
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
    /// The volume needs a check for what the records do not say.
    unsure: bool,
    passed: usize,
    /// The number of the commit.
    turn: usize,
    /// About how many bytes all of this takes.
    held: usize,
}
impl Work {
    fn pass(&mut self, count: usize) {
        self.passed += count;
        self.unsure |= count > 0;
    }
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
    /// hangs on it.
    pub(super) fn do_fast(&mut self, log: &Log, last: usize) -> Result<Changes> {
        self.counted = true;
        self.learn_blocks()?;
        let mut work = Work::default();
        for i in 1..=last {
            let block = self.log_blocks(log.places[log.end + i], 1)?;
            for (kind, value) in fields(&block).0 {
                work.turn += usize::from(kind == END);
                let Some(record) = Record::of(kind, value) else {
                    continue;
                };
                match self.follow_record(&mut work, record) {
                    Err(e) if is_unfit(&e) => work.pass(1),
                    done => done?,
                }
                if work.held > HELD {
                    return Err(unfit());
                }
            }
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
        Ok(Changes {
            blocks: std::mem::take(&mut self.disk.staged).into_iter().collect(),
            sure: !work.unsure,
            passed: work.passed,
        })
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
            doubt: false,
            same: false,
            lay: Lay::new(),
            recent: (0, Vec::new()),
            moved: false,
            told: None,
            ahead: 0,
            names: 0,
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
            side.gone = word(&inode, 26) == 0;
            side.doubt = side.gone;
            side.names = usize::from(is_directory(&inode) && !side.gone);
            side.inode = Some(inode.clone());
            side.was = Some(inode);
            side.same = true;
        }
        work.held += 1024 + 128 * (side.old.len() + side.leads.len());
        Ok(entry.insert(side))
    }
    /// The names of a directory. One that is not on the disk begins without any, also where the
    /// records did not tell its inode, because it is gone already.
    fn folder_of<'w>(&mut self, work: &'w mut Work, n: usize) -> Result<&'w mut Folder> {
        if !work.folders.contains_key(&n) {
            let side = self.side(work, n)?;
            let mut before = BTreeMap::new();
            if let Some(inode) = side.was.as_ref().filter(|_| side.same) {
                let flags = long(inode, 32);
                if !is_directory(inode) || flags & FOLDS_CASE != 0 && flags & ENCRYPTED != 0 {
                    // With both flags, each entry has a hash behind its name, which needs the key.
                    return Err(unfit());
                }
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
    fn follow_record(&mut self, work: &mut Work, record: Record) -> Result<()> {
        let turn = work.turn;
        match record {
            Record::Inode { n, bytes } => {
                let size = self.disk.inode_bytes();
                if bytes.len() < 128 || bytes.len() > size {
                    return Err(unfit());
                }
                let side = self.side(work, n)?;
                // A number that was free between has another generation.
                let doubt = side.doubt;
                let is_it = |inode: &&Vec<u8>| {
                    (!doubt || inode[100..104] == bytes[100..104])
                        && mode(inode) >> 12 == mode(&bytes) >> 12
                };
                let old = side.inode.as_ref().filter(is_it).cloned();
                if old.is_none() {
                    (side.same, side.moved, side.names) = (false, false, 0);
                    side.lay.clear();
                    if side.recent.0 == turn {
                        for run in &side.recent.1 {
                            put_run(&mut side.lay, *run);
                        }
                    }
                }
                side.recent.1.clear();
                side.gone = word(&bytes, 26) == 0;
                side.doubt = side.gone;
                (side.told, side.ahead) = (Some(turn), 0);
                let mut inode = old.clone().unwrap_or_else(|| vec![0; size]);
                inode[..bytes.len()].copy_from_slice(&bytes);
                // The place of the next orphan is that on the disk.
                let next = side.was.as_ref().map_or(0, |was| long(was, 20));
                put32(&mut inode, 20, next);
                let extents = |inode: &[u8]| long(inode, 32) & EXTENT_LIST;
                if is_directory(&inode) {
                    // What the records say of a directory is its names. It gets the blocks for
                    // them later, and has what it had on the disk until then.
                    if let Some(old) = &old {
                        let form = INDEX | EXTENT_LIST | INLINE;
                        let flags = long(&bytes, 32) & !form | long(old, 32) & form;
                        put32(&mut inode, 32, flags);
                        for part in [4..8, 28..32, 40..100, 108..112] {
                            inode[part.clone()].copy_from_slice(&old[part]);
                        }
                    }
                } else if self.has_list(&inode) {
                    // Only the other records say where the blocks lie: an index in this one can
                    // lead to blocks that were never written.
                    match old.filter(|old| self.has_list(old) && extents(old) == extents(&bytes)) {
                        Some(old) => {
                            inode[40..100].copy_from_slice(&old[40..100]);
                            inode[28..32].copy_from_slice(&old[28..32]);
                        }
                        None => {
                            side.moved = true;
                            inode[40..100].fill(0);
                            if extents(&bytes) != 0 {
                                put(&mut inode, 40, 0xf30a);
                                put(&mut inode, 44, 4);
                            }
                        }
                    }
                } else {
                    side.lay.clear();
                }
                side.inode = Some(inode);
                if !side.same {
                    // The names of a directory that had the number went with it.
                    work.folders
                        .retain(|&dir, folder| dir != n || folder.before.is_empty());
                }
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
                    // The records do not name these, and a check puts them right.
                    work.unsure = true;
                    return Ok(());
                }
                self.side(work, n)?;
                work.held += 96 + name.len();
                let folder = self.folder_of(work, above)?;
                let now = match folder.now.get(&name) {
                    Some(now) => *now,
                    None => folder.before.get(&name).copied(),
                };
                if what != UNLINK && now != Some(n) {
                    folder.now.insert(name, Some(n));
                    if let Some(old) = now {
                        self.count_name(work, old, UNLINK)?;
                    }
                    self.count_name(work, n, what)?;
                } else if what == UNLINK && now == Some(n) {
                    folder.now.insert(name, None);
                    self.count_name(work, n, what)?;
                }
            }
        }
        Ok(())
    }
    /// Give an inode a link more, or take one from it, and the inode with the last one. A record
    /// of the inode in the same commit has the names already that come behind it.
    fn count_name(&mut self, work: &mut Work, n: usize, what: usize) -> Result<()> {
        let turn = work.turn;
        let side = self.side(work, n)?;
        let Some(inode) = side.inode.as_mut().filter(|_| !side.gone) else {
            return Ok(());
        };
        let count = |count: usize| match what {
            UNLINK => count.saturating_sub(1),
            _ => (count + 1).min(65000),
        };
        let left = if is_directory(inode) {
            side.names = count(side.names);
            side.names
        } else if side.told == Some(turn) && (what != UNLINK || side.ahead > 0) {
            side.ahead = match what {
                LINK => side.ahead + 1,
                MAKE => side.ahead,
                _ => side.ahead - 1,
            };
            return Ok(());
        } else {
            let links = count(word(inode, 26));
            put(inode, 26, links);
            links
        };
        side.gone = left == 0;
        side.doubt |= side.gone;
        Ok(())
    }
    /// The inodes that the volume lists as orphans.
    fn listed(&mut self) -> Result<BTreeSet<usize>> {
        let mut all = BTreeSet::new();
        if let Some(n) = self.orphan_file() {
            all.extend(self.all_orphans(n)?);
        }
        let mut next = long(&self.disk.sb, 0xe8);
        while next >= self.first_inode() && next <= self.inodes() && all.insert(next) {
            next = long(&self.inode(next)?, 20);
        }
        Ok(all)
    }
    /// The names that change in each directory, with what they led to and lead to now, and the
    /// directory above each new one. One that would lead to nothing is passed over.
    fn settle_names(&mut self, work: &mut Work) -> (Names, BTreeMap<usize, usize>) {
        let (mut names, mut above) = (Names::new(), BTreeMap::new());
        let mut more: BTreeMap<usize, isize> = BTreeMap::new();
        let mut passed = 0;
        for (dir, folder) in std::mem::take(&mut work.folders) {
            let stays = work.sides.get(&dir).and_then(Side::folder).is_some();
            let mut changes = Vec::new();
            for (name, new) in folder.now {
                let before = folder.before.get(&name).copied();
                let side = |n: &usize| work.sides.get(n).filter(|_| stays);
                let now = new.filter(|n| side(n).and_then(Side::live).is_some());
                passed += usize::from(now != new);
                // A new file with the number and the name of an old one can be of another type.
                let same = |n: &usize| side(n).is_some_and(|side| side.same);
                if now == before && now.as_ref().is_none_or(same) {
                    continue;
                }
                if let Some(n) = before.filter(same) {
                    *more.entry(n).or_default() -= 1;
                }
                if let Some(n) = now {
                    *more.entry(n).or_default() += 1;
                    above.insert(n, dir);
                }
                changes.push((name, before, now));
            }
            if stays && !changes.is_empty() {
                names.insert(dir, changes);
            }
        }
        work.pass(passed);
        for (n, side) in &work.sides {
            let was = side.was.as_ref().filter(|_| side.same);
            let Some(inode) = side.live() else {
                // The one above has a link less.
                work.unsure |= was.is_some_and(|was| is_directory(was));
                continue;
            };
            let links = was.map_or(0, |was| word(was, 26) as isize);
            let links = links + more.get(n).copied().unwrap_or(0);
            let values = |inode: &Vec<u8>| self.attributes_at(inode);
            work.unsure |= match is_directory(inode) {
                true => was != Some(inode) && !side.same || more.contains_key(n),
                false => links != word(inode, 26) as isize,
            };
            work.unsure |= values(inode) != was.and_then(values);
        }
        (names, above)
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
    /// Change the bitmaps, the inodes, and the directories.
    fn settle_fast(&mut self, work: &mut Work) -> Result<()> {
        let (names, above) = self.settle_names(work);
        let listed = match self.listed() {
            Err(e) if is_unfit(&e) => {
                work.unsure = true;
                BTreeSet::new()
            }
            listed => listed?,
        };
        let none = || Blocks::none(&self.disk);
        let (mut left, mut wanted) = (none(), none());
        let all = self.disk.first..self.disk.blocks;
        for side in work.sides.values_mut() {
            let Some(inode) = side.live() else { continue };
            if is_directory(inode) {
                side.lay = side.old.clone();
            } else if !self.has_list(inode) && !side.lay.is_empty() {
                work.passed += 1;
                work.unsure = true;
                side.lay.clear();
            }
            if side.stays() && side.changes() {
                for span in self.spans(&parts_of(&side.old)) {
                    left.claim(span.start, span.len(), |_| {});
                }
            }
        }
        for (&n, side) in &work.sides {
            let Some(was) = side.was.as_ref().filter(|_| !side.stays()) else {
                continue;
            };
            let mut was = was.clone();
            let named = word(&was, 26) != 0;
            put(&mut was, 26, 0);
            self.stage_inode(n, was)?;
            if side.live().is_some() || named && !listed.contains(&n) {
                self.release_file(n, true)?;
            } else {
                // It goes with the other orphans.
                work.unsure |= !listed.contains(&n);
            }
        }
        // A block that a file keeps is not given back between.
        for run in left.within(all.clone()) {
            self.blocks.remove(run);
        }
        // What each file has at the end. No two have the same block.
        let mut parts: BTreeMap<usize, Vec<Part>> = BTreeMap::new();
        let mut passed = 0;
        for (&n, side) in &mut work.sides {
            let Some(inode) = side.live() else { continue };
            if is_directory(inode) || !side.changes() {
                continue;
            }
            passed += self.unshared(&mut side.lay);
            let list = parts_of(&side.lay);
            for span in self.spans(&list) {
                wanted.claim(span.start, span.len(), |_| {});
                self.blocks.claim(span.start, span.len(), |_| {});
            }
            parts.insert(n, list);
        }
        work.pass(passed);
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
            let changed = side.told.is_some() || side.was.as_ref() != Some(inode);
            if changed {
                self.stage_inode(n, inode.clone())?;
            }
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
            let rest = match side.live().is_some_and(|inode| self.has_list(inode)) {
                true => self.remake(n, &list, pool, true)?,
                false => pool.iter().map(|part| part.block).collect(),
            };
            for at in rest {
                self.release(at)?;
            }
        }
        for (&n, side) in &work.sides {
            if let Some(inode) = side.folder().filter(|_| !side.same) {
                let above = above.get(&n).copied().unwrap_or(2);
                self.begin_folder(n, inode.clone(), above)?;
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
                    let inode = work.sides.get(&n).and_then(Side::live);
                    new.push((&name[..], n, kind(inode.ok_or_else(unfit)?)));
                }
            }
            self.rename_in(dir, &gone, &new)?;
        }
        Ok(())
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
