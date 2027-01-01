//! The volume under a check: what it holds, and what the repairs will change.
//! Nothing is written before the end, except what the journal holds.
use super::super::files::is_directory;
use super::super::layout::*;
use super::super::*;
use super::copies::{load, Loaded, Source};
use super::inline::APART;
use super::maps::{Blocks, Inodes, USED};
use super::pages::Kept;
use super::resize::Room;
use super::worn::Listed;
use super::{Census, Event, Halt, Mode, Problem, Request, Tell};
use crate::crc::{crc32c, inode_sum};
use crate::hash;
use crate::make::quota::FILES;
use std::collections::{BTreeMap, BTreeSet};

/// A directory: which inode, what its ".." says, and which directory names it.
pub(super) struct Folder {
    pub node: usize,
    pub above: usize,
    pub parent: usize,
}
/// Blocks of a directory that follow each other. The first one stands alone.
pub(super) struct Page {
    pub node: usize,
    pub index: usize,
    pub block: usize,
    pub count: usize,
}
/// A block of attributes, which inodes with the same ones share.
pub(super) struct Shared {
    pub said: usize,
    pub found: usize,
    /// The inodes that have the values of some, and how many blocks they take.
    pub values: Vec<usize>,
    pub blocks: usize,
}
/// The hashes in an indexed directory.
pub(super) struct Hashes {
    /// How names are hashed there.
    pub kind: u8,
    /// The least and the greatest one in each of its blocks. A block without names has a
    /// least one above the greatest.
    pub spans: Vec<(u32, u32)>,
}
/// How the encrypted files are encrypted. Many have the same policy.
#[derive(Default)]
pub(super) struct Policies {
    known: BTreeMap<Vec<u8>, usize>,
    of: BTreeMap<usize, usize>,
}
impl Policies {
    /// Remember what the attribute of an inode says. By the kernel.org documentation on
    /// fscrypt a policy of the first version has 12 bytes, and one of the second 24. Here 16
    /// random bytes follow, which each file has for itself.
    pub fn add(&mut self, n: usize, value: &[u8]) {
        let sound = matches!((value.len(), value.first()), (28, Some(1)) | (40, Some(2)));
        let id = if sound {
            let next = self.known.len() + 1;
            let policy = &value[..value.len() - 16];
            *self.known.entry(policy.to_vec()).or_insert(next)
        } else {
            0
        };
        self.of.insert(n, id);
    }
    /// Which policy an encrypted inode has, where 0 stands for one that cannot be read.
    pub fn get(&self, n: usize) -> Option<usize> {
        self.of.get(&n).copied()
    }
    pub fn clear(&mut self) {
        self.known.clear();
        self.of.clear();
    }
}
#[derive(Default)]
pub(super) struct Tally {
    /// Something wrong was left as it is.
    pub errors: bool,
    pub modified: bool,
    pub repaired: bool,
    /// What was left hides which blocks or inodes are in use.
    pub hidden: bool,
}
/// How a check ended.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum End {
    /// The volume was clean, and nothing asked for a check.
    Skipped,
    Done,
    /// It ended before the last pass.
    Stopped,
}
/// What a check finds out that it should have known from the start.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Learned {
    Group(usize),
    /// An inode, and the mode that it has.
    Mode(usize, usize),
}
/// The repairs that were agreed on at some time.
pub(super) struct Before {
    sb: Vec<u8>,
    staged: BTreeMap<usize, Vec<u8>>,
    copied: BTreeMap<usize, (usize, usize)>,
    table: Vec<u8>,
    changed: BTreeSet<usize>,
    blank: Vec<std::ops::Range<usize>>,
    remake_journal: bool,
    reseeded: bool,
    in_pieces: Option<usize>,
    listed: Option<Listed>,
}
pub(super) struct Volume<'a> {
    pub f: &'a mut File,
    pub disk: Disk,
    /// The superblock as it was read.
    was: Vec<u8>,
    /// The descriptors of all groups.
    pub table: Vec<u8>,
    /// The groups whose descriptors change.
    pub changed: BTreeSet<usize>,
    source: Source,
    /// The group whose copy stands for the superblock.
    pub copy: Option<usize>,
    /// The descriptors are copies.
    pub old: bool,
    /// The volume is that of a change which was cut short.
    pub switch: Option<super::switch::Numbers>,
    /// The volume is as it was before such a change, and its magic number is gone.
    pub given_up: bool,
    pub time: usize,
    pub mode: Mode,
    pub tell: Tell<'a>,
    pub label: Vec<u8>,
    pub tally: Tally,
    /// How many KiB were written before the end.
    pub written: usize,
    /// The check ends after the journal, unless that asks for more.
    pub replay: bool,
    /// Fast commits were done, and are the only reason for the check so far.
    pub followed: bool,
    /// Directories are made as short as they can be.
    pub pack: bool,
    /// Files get trees of extents.
    pub convert: bool,
    /// The list of damaged blocks that takes the place of the old one.
    pub listed: Option<Listed>,

    pub blocks: Blocks,
    /// The blocks that more than one thing uses.
    pub twice: Blocks,
    /// Those that the filesystem needs for itself.
    pub fixed: Blocks,
    /// The inodes whose lists of blocks are made again, without what was damaged.
    pub mend: Vec<usize>,
    /// Inodes with pointers, where only extents can say which clusters a file has.
    pub mapped: Vec<usize>,
    /// What the filesystem needs, where files get clusters: it can share those.
    pub exact: Option<Blocks>,
    /// Inodes whose blocks do not lie in their clusters as they should, and how many
    /// blocks they get instead.
    pub crooked: BTreeMap<usize, usize>,
    /// Blocks moved, so that the check goes back to the first pass.
    pub redo: bool,
    /// The bitmaps and the counts of the groups are those of a sound volume.
    pub counted: bool,
    /// The last pass that was begun, which is not said again.
    pub shown: u8,
    /// The pass that runs.
    pub now: u8,
    /// Where to look for free blocks next.
    pub near: usize,
    /// The blocks that were free and are taken by a repair.
    pub taken: Blocks,
    /// Some of them were taken before all names were read.
    pub doubtful: bool,
    /// The blocks of old lists that are not used any more.
    pub spared: Blocks,
    /// How many blocks are still to be taken for copies.
    pub owed: usize,
    /// The only blocks that may be taken, while the volume changes its size.
    pub free: Option<Room>,
    /// All that the volume had before such a change, and all that it gets for itself with it.
    /// `is_free_now` answers by this alone whether a copy may be written somewhere.
    pub busy: Option<Blocks>,
    /// What had the check begin again: groups whose descriptors hid inodes, and
    /// inodes with the wrong type.
    pub learned: Vec<Learned>,
    /// Free blocks that zeros go to.
    pub blank: Vec<std::ops::Range<usize>>,
    /// The journal was taken away, and a new one takes its place.
    pub remake_journal: bool,
    /// The device with the journal, if that has one to itself: where it is said to be, and
    /// as it was opened.
    pub journal_path: Option<PathBuf>,
    pub apart: Option<File>,
    /// Files get their own copies of the blocks that they share by design.
    pub unshare: bool,
    /// The block that keeps two hosts apart is made again.
    pub remake_sign: bool,
    /// The device, as other hosts see who has it.
    pub name: OsString,
    /// The inode of the journal, if it was damaged and is right in memory alone.
    pub journal_inode: Option<Vec<u8>>,
    /// The inode with the room for more groups is made again.
    pub remake_room: bool,
    /// The files that count users, groups, and projects which cannot be those that the
    /// superblock names.
    pub strange: [bool; 3],
    /// Memory for an inode as it was before its check.
    pub before: Vec<u8>,
    /// Entries that had no room in the block of their directory.
    pub homeless: Vec<(usize, Kept)>,
    /// The questions that were answered with a no, which are not asked again.
    pub declined: BTreeSet<String>,
    pub nodes: Inodes,
    /// In the order of their inodes.
    pub folders: Vec<Folder>,
    pub pages: Vec<Page>,
    pub shared: BTreeMap<usize, Shared>,
    /// Inodes with the value of an attribute, and how many lead to each.
    pub values: BTreeMap<usize, usize>,
    /// Those that say of themselves that they are one.
    pub marked: Vec<usize>,
    /// Which types the names of each inode give, once that is asked.
    pub named: Option<Vec<u8>>,
    /// Directories with names that may have changed without a trace.
    pub unsure: BTreeSet<usize>,
    /// The hashes in indexes may be of another seed than the superblock has.
    pub reseeded: bool,
    /// The hashes of the names of directories with an index.
    pub hashes: BTreeMap<usize, Hashes>,
    pub policies: Policies,
    /// Directories whose index was taken away, and is made again.
    pub rebuild: BTreeSet<usize>,
    /// Directories with a name that stands twice in one block.
    pub again: BTreeSet<usize>,
    /// The directory /lost+found.
    pub lost: Option<usize>,
    /// The names in it, once something goes there.
    pub given: Option<BTreeSet<Vec<u8>>>,
    /// Which of `folders` the root leads to, or a question was asked about.
    pub reached: Vec<bool>,
    /// A file is longer than the first ext2 allows.
    pub large: bool,
    pub fragmented: usize,
    /// How many there were before some of them got copies of blocks.
    pub in_pieces: Option<usize>,
    pub census: Census,
    /// The blocks that a change by hand replaced, as they were staged before.
    pub replaced: Option<BTreeMap<usize, Option<Vec<u8>>>>,
    /// The superblock that is in use while the volume gets other checksums.
    pub meanwhile: Option<Vec<u8>>,
    /// Gets what blocks hold before they are written.
    pub log: Option<&'a mut Undo>,
}
impl<'a> Volume<'a> {
    pub fn new(
        f: &'a mut File,
        loaded: Loaded,
        source: Source,
        request: Request<'a>,
        tell: Tell<'a>,
    ) -> Self {
        let Loaded {
            disk,
            table,
            copy,
            old,
            switch,
            given_up,
        } = loaded;
        let label = disk.sb[120..136]
            .split(|&b| b == 0)
            .next()
            .unwrap()
            .to_vec();
        Self {
            blocks: Blocks::none(&disk),
            twice: Blocks::none(&disk),
            fixed: Blocks::none(&disk),
            mend: Vec::new(),
            crooked: BTreeMap::new(),
            mapped: Vec::new(),
            exact: None,
            redo: false,
            counted: false,
            shown: 0,
            now: 0,
            near: disk.first,
            taken: Blocks::none(&disk),
            doubtful: false,
            owed: 0,
            free: None,
            busy: None,
            spared: Blocks::none(&disk),
            learned: Vec::new(),
            blank: Vec::new(),
            remake_journal: false,
            journal_inode: None,
            remake_room: false,
            strange: [false; 3],
            before: Vec::new(),
            homeless: Vec::new(),
            declined: BTreeSet::new(),
            nodes: Inodes::new(disk.ipg, disk.count),
            folders: Vec::new(),
            pages: Vec::new(),
            shared: BTreeMap::new(),
            values: BTreeMap::new(),
            marked: Vec::new(),
            named: None,
            unsure: BTreeSet::new(),
            reseeded: false,
            hashes: BTreeMap::new(),
            policies: Policies::default(),
            rebuild: BTreeSet::new(),
            again: BTreeSet::new(),
            lost: None,
            given: None,
            reached: Vec::new(),
            large: false,
            fragmented: 0,
            in_pieces: None,
            census: Census::default(),
            replaced: None,
            meanwhile: None,
            log: request.log,
            remake_sign: false,
            journal_path: request.journal,
            apart: None,
            unshare: request.unshare && disk.restrict() & SHARED_BLOCKS != 0,
            name: request.name,
            was: disk.sb.clone(),
            f,
            table,
            changed: if old {
                (0..disk.count).collect()
            } else {
                BTreeSet::new()
            },
            source,
            copy,
            old,
            switch,
            given_up,
            time: request.time,
            replay: request.replay,
            followed: false,
            pack: request.pack,
            convert: request.convert,
            listed: None,
            mode: request.mode,
            tell,
            label,
            tally: Tally::default(),
            written: 0,
            disk,
        }
    }
    /// Read the volume again, after the journal changed it.
    pub fn reload(&mut self) -> Result<()> {
        // The journal can hold a sound superblock in the place of a damaged one.
        let loaded = load(self.f, self.source, &mut |_| Ok(true))?;
        (self.disk, self.table, self.old) = (loaded.disk, loaded.table, loaded.old);
        (self.copy, self.switch) = (loaded.copy, loaded.switch);
        self.changed.clear();
        if self.old {
            self.changed.extend(0..self.disk.count);
        }
        self.was = self.disk.sb.clone();
        self.restart();
        if let Some(inode) = self.journal_inode.clone() {
            if self.journal_places(8).is_none() {
                self.stage_inode(8, inode)?;
            }
        }
        Ok(())
    }
    /// Have the superblock name the journal, also when nothing else changes.
    pub fn journal_is(&mut self, n: usize) {
        for sb in [&mut self.disk.sb, &mut self.was] {
            put32(sb, 0xe0, n);
            let compat = long(sb, 92) | JOURNAL;
            put32(sb, 92, compat);
        }
    }
    /// Leave the volume as it was after the replay of its journal.
    pub fn forget(&mut self) {
        self.disk.staged.clear();
        self.disk.copied.clear();
        self.forget_taken();
        self.blank.clear();
        self.remake_journal = false;
        self.changed.clear();
        let done = self.disk.incompat() & NEEDS_RECOVERY == 0;
        self.disk.sb = self.was.clone();
        if done {
            let incompat = self.disk.incompat() & !NEEDS_RECOVERY;
            put32(&mut self.disk.sb, 96, incompat);
        }
        (self.tally.modified, self.tally.repaired) = (false, false);
    }
    fn forget_taken(&mut self) {
        let disk = &self.disk;
        self.taken = Blocks::none(&disk);
        self.spared = Blocks::none(&disk);
        self.doubtful = false;
    }
    /// The repairs so far.
    pub fn before(&self) -> Before {
        Before {
            sb: self.disk.sb.clone(),
            staged: self.disk.staged.clone(),
            copied: self.disk.copied.clone(),
            table: self.table.clone(),
            changed: self.changed.clone(),
            blank: self.blank.clone(),
            remake_journal: self.remake_journal,
            reseeded: self.reseeded,
            in_pieces: self.in_pieces,
            listed: self.listed.clone(),
        }
    }
    /// Go back to the repairs of a time when all blocks in use were not yet known,
    /// if blocks were taken since that can be some of those. Only what was learned
    /// stays.
    pub fn go_back(&mut self, before: &Before) -> Result<()> {
        let known = self.learned.split_last();
        if known.is_some_and(|(last, others)| others.contains(last)) {
            return Err(Error::other("the repairs did not come to an end"));
        }
        if self.taken.len() == 0 {
            return Ok(());
        }
        self.disk.sb = before.sb.clone();
        self.disk.staged = before.staged.clone();
        self.disk.copied = before.copied.clone();
        self.table = before.table.clone();
        self.changed = before.changed.clone();
        self.blank = before.blank.clone();
        self.remake_journal = before.remake_journal;
        self.reseeded = before.reseeded;
        self.in_pieces = before.in_pieces;
        self.listed = before.listed.clone();
        self.forget_taken();
        for i in 0..self.learned.len() {
            match self.learned[i] {
                Learned::Group(g) => self.whole_group(g),
                Learned::Mode(n, mode) => self.edit_inode(n, |inode| put(inode, 0, mode))?,
            }
        }
        Ok(())
    }
    /// Have all inodes of a group read, whatever it says of them.
    fn whole_group(&mut self, g: usize) {
        self.describe(g, |d| {
            d.clear(INODES_UNUSED);
            d.unused(0);
        });
    }
    /// Begin the check again, with something that it should have known.
    pub fn learn(&mut self, what: Learned) -> Error {
        if let Learned::Group(g) = what {
            self.whole_group(g);
        }
        self.learned.push(what);
        Error::other(Halt::Restart)
    }
    /// Forget what was found, to check again from the start.
    pub fn restart(&mut self) {
        let disk = &self.disk;
        self.blocks = Blocks::none(&disk);
        self.twice = Blocks::none(&disk);
        self.fixed = Blocks::none(&disk);
        self.mend.clear();
        self.crooked.clear();
        self.mapped.clear();
        self.nodes = Inodes::new(disk.ipg, disk.count);
        self.folders.clear();
        self.pages.clear();
        self.shared.clear();
        self.values.clear();
        self.marked.clear();
        self.named = None;
        self.unsure.clear();
        self.hashes.clear();
        self.policies.clear();
        self.rebuild.clear();
        self.again.clear();
        self.lost = None;
        self.given = None;
        self.reached.clear();
        self.homeless.clear();
        self.remake_room = false;
        self.owed = 0;
        self.counted = false;
        self.large = false;
        self.fragmented = 0;
        self.census = Census::default();
    }
    pub fn count(&self) -> usize {
        self.disk.count
    }
    /// How many inodes there are.
    pub fn inodes(&self) -> usize {
        long(&self.disk.sb, 0)
    }
    /// The first inode that is not kept for a purpose of its own.
    pub fn first_inode(&self) -> usize {
        if long(&self.disk.sb, 76) == 0 {
            11
        } else {
            long(&self.disk.sb, 84)
        }
    }
    /// The inode of the file that lists orphans, if there is one.
    pub fn orphan_file(&self) -> Option<usize> {
        let n = long(&self.disk.sb, 0x280);
        let fits = (self.first_inode()..=self.inodes()).contains(&n);
        (fits && self.disk.compat() & ORPHAN_FILE != 0).then_some(n)
    }
    /// The inode of the file that counts what users, groups, or projects have, if
    /// there is one.
    pub fn quota_file(&self, kind: usize) -> Option<usize> {
        let on = self.disk.restrict() & QUOTA != 0 && !self.strange[kind];
        let n = long(&self.disk.sb, FILES[kind].2);
        (on && n != 0).then_some(n)
    }
    /// Whether an inode past the reserved ones belongs to the volume itself, so that no
    /// directory names it.
    pub fn is_kept(&self, n: usize) -> bool {
        [self.orphan_file(), self.quota_file(2)].contains(&Some(n))
    }
    pub fn group(&self, g: usize) -> Group {
        let at = g * self.disk.desc;
        self.disk.described(g, &self.table[at..at + self.disk.desc])
    }
    /// The same without the checksum that it should have.
    pub fn unproved(&self, g: usize) -> Group {
        let at = g * self.disk.desc;
        self.disk.unproved(&self.table[at..at + self.disk.desc])
    }
    /// Change the descriptor of a group.
    pub fn describe(&mut self, g: usize, change: impl FnOnce(&mut Described)) {
        let (at, len) = (g * self.disk.desc, self.disk.desc);
        let mut fields = Described(&mut self.table[at..at + len]);
        change(&mut fields);
        if let Some(sum) = self.disk.group_sum(g, &self.table[at..at + len]) {
            put(&mut self.table[at..at + len], 30, sum);
        }
        self.changed.insert(g);
    }
    pub fn block(&mut self, n: usize) -> Result<Vec<u8>> {
        if n >= APART {
            return self.inline_page(n - APART);
        }
        self.disk.block(self.f, n)
    }
    /// Blocks that follow each other, with the repairs that they will get.
    pub fn run(&mut self, first: usize, count: usize) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        self.run_into(first, count, &mut data)?;
        Ok(data)
    }
    /// The same into memory that is used again, which costs less than new memory.
    pub fn run_into(&mut self, first: usize, count: usize, data: &mut Vec<u8>) -> Result<()> {
        if first
            .checked_add(count)
            .is_none_or(|end| end > self.disk.blocks)
        {
            return Err(bad());
        }
        let size = self.disk.size;
        let last = self.disk.copied.range(..first + count).next_back();
        if last.is_some_and(|(&at, &(_, copied))| at + copied > first) {
            data.clear();
            for n in first..first + count {
                data.extend(self.block(n)?);
            }
            return Ok(());
        }
        data.resize(count * size, 0);
        read_into(self.f, first * size, data)?;
        for (n, block) in self.disk.staged.range(first..first + count) {
            data[(n - first) * size..(n - first + 1) * size].copy_from_slice(block);
        }
        Ok(())
    }
    pub fn stage(&mut self, n: usize, block: Vec<u8>) {
        debug_assert_eq!(block.len(), self.disk.size);
        if let Some(replaced) = &mut self.replaced {
            let staged = &self.disk.staged;
            replaced.entry(n).or_insert_with(|| staged.get(&n).cloned());
        }
        self.disk.staged.insert(n, block);
    }
    /// The block that holds an inode, and the place in it.
    pub fn inode_place(&self, n: usize) -> (usize, usize) {
        let i = (n - 1) % self.disk.ipg * self.disk.inode_bytes();
        let table = self.unproved((n - 1) / self.disk.ipg).table;
        (table + i / self.disk.size, i % self.disk.size)
    }
    pub fn inode(&mut self, n: usize) -> Result<Vec<u8>> {
        // An entry of a damaged directory can name any number.
        if n == 0 || n > self.inodes() {
            return Err(NO_INODE.into());
        }
        let (block, at) = self.inode_place(n);
        let end = at + self.disk.inode_bytes();
        self.disk.part(self.f, block, at, end - at)
    }
    /// Give an inode its checksum, and stage it.
    pub fn stage_inode(&mut self, n: usize, mut inode: Vec<u8>) -> Result<()> {
        self.disk.odd.remove(&n);
        if self.disk.has_sums() {
            let sum = inode_sum(self.disk.seed, n, &inode);
            put(&mut inode, 0x7c, sum & 0xffff);
            if inode.len() > 128 && word(&inode, 128) >= 4 {
                put(&mut inode, 0x82, sum >> 16);
            }
        }
        let (block, at) = self.inode_place(n);
        let mut data = self.block(block)?;
        data[at..at + inode.len()].copy_from_slice(&inode);
        self.stage(block, data);
        Ok(())
    }
    pub fn edit_inode(&mut self, n: usize, change: impl FnOnce(&mut Vec<u8>)) -> Result<()> {
        let mut inode = self.inode(n)?;
        change(&mut inode);
        self.stage_inode(n, inode)
    }
    /// How the names of a directory are hashed whose index says this, if that is known. The
    /// superblock says whether bytes above 127 were taken for negative ones.
    pub fn hash_kind(&self, inode: &[u8], said: u8) -> Option<u8> {
        let unsigned = long(&self.disk.sb, 0x160) & 2 != 0 && said < hash::UNSIGNED;
        let kind = said + if unsigned { hash::UNSIGNED } else { 0 };
        // Encrypted names are the same in capitals only for whoever has the key.
        let plain = long(inode, 32) & FOLDS_CASE == 0 || long(inode, 32) & ENCRYPTED == 0;
        (plain && self.hash_of(kind, b"", false).is_some()).then_some(kind)
    }
    /// The hash of a name. In a directory where capitals are the same as small letters, that is
    /// known of a name of ASCII alone.
    pub fn hash_of(&self, kind: u8, name: &[u8], folds: bool) -> Option<(u32, u32)> {
        let seed = self.disk.sb[0xec..0xfc].try_into().ok()?;
        if !folds {
            return hash::hash(kind, seed, name);
        }
        let name = name.is_ascii().then(|| name.to_ascii_lowercase())?;
        hash::hash(kind, seed, &name)
    }
    pub fn folder(&self, n: usize) -> Option<usize> {
        self.folders.binary_search_by_key(&n, |d| d.node).ok()
    }

    /// Say what is wrong, and ask whether to repair it.
    pub fn ask(&mut self, problem: Problem) -> Result<bool> {
        if self.declined.contains(&problem.text) && !problem.text.is_empty() {
            return Ok(false);
        }
        let stops = self.mode == Mode::Preen && problem.stops;
        let yes = (self.tell)(&self.label, Event::Problem(&problem))?
            && !stops
            && !problem.left
            && !self.looks();
        if yes {
            self.tally.modified |= problem.counts;
            self.tally.repaired |= problem.counts;
        } else {
            self.tally.errors |= problem.stays;
            if self.mode == Mode::Ask {
                self.declined.insert(problem.text);
            }
        }
        if stops {
            self.tally.errors = true;
            return Err(Error::other(Halt::Stopped));
        }
        Ok(yes)
    }
    /// Say what is wrong and not repaired here. The same question as that of the
    /// original stands where nothing is repaired anyway.
    pub fn leave(&mut self, problem: Problem) -> Result<()> {
        self.ask(problem.left()).map(|_| ())
    }
    /// The same for what hides which blocks or inodes are in use, so that the
    /// check must end before it takes them for free.
    pub fn hide(&mut self, problem: Problem) -> Result<()> {
        self.tally.hidden = true;
        self.leave(problem)
    }
    /// Ask about what hides which blocks or inodes are in use while it stays.
    pub fn must(&mut self, problem: Problem) -> Result<bool> {
        let yes = self.ask(problem)?;
        self.tally.hidden |= !yes;
        Ok(yes)
    }
    /// The same for what shows that the inodes are not where they were looked for.
    /// What was to be repaired by then could be the data of a file.
    pub fn give_up(&mut self, problem: Problem) -> Result<()> {
        if self.looks() {
            return self.hide(problem);
        }
        self.forget();
        self.hide(problem)?;
        Err(Error::other(Halt::Stopped))
    }
    pub fn note(&mut self, text: &str) -> Result<bool> {
        let made = (self.tell)(&self.label, Event::Note(text))? && !self.looks();
        self.tally.modified |= made;
        Ok(made)
    }
    /// What was asked for, once for many of a kind.
    pub fn settled(&mut self, text: &str, done: bool) -> Result<()> {
        let done = if done { "FIXED" } else { "IGNORED" };
        (self.tell)(&self.label, Event::Settled(text, done)).map(|_| ())
    }
    /// The same for what is taken away.
    pub fn cleared(&mut self, text: &str, done: bool) -> Result<()> {
        let done = if done { "CLEARED" } else { "IGNORED" };
        (self.tell)(&self.label, Event::Settled(text, done)).map(|_| ())
    }
    pub fn pass(&mut self, n: u8) -> Result<()> {
        self.now = n;
        if n <= self.shown {
            return Ok(());
        }
        self.shown = n;
        (self.tell)(&self.label, Event::Pass(n)).map(|_| ())
    }
    /// Say how much of the pass is done.
    pub fn step(&mut self, done: usize, all: usize) -> Result<()> {
        (self.tell)(&self.label, Event::Progress(self.now, done, all)).map(|_| ())
    }
    pub fn named(&mut self, text: &str) -> Result<()> {
        (self.tell)(&self.label, Event::Named(text)).map(|_| ())
    }
    pub fn say(&mut self, text: &str) -> Result<()> {
        (self.tell)(&self.label, Event::Line(text)).map(|_| ())
    }
    pub fn warn(&mut self, text: &str) -> Result<()> {
        (self.tell)(&self.label, Event::Warning(text)).map(|_| ())
    }
    pub fn told(&mut self, text: &str) -> Result<()> {
        (self.tell)(&self.label, Event::Told(text)).map(|_| ())
    }
    /// Whether the check only looks.
    pub fn looks(&self) -> bool {
        self.mode == Mode::Read
    }

    /// The state of the checksums in a directory or a tree of extents.
    pub fn seed(&self, n: usize, inode: &[u8]) -> u32 {
        self.disk.inode_seed(n, inode)
    }
    pub fn attribute_sum(&self, at: usize, block: &[u8]) -> usize {
        let state = crc32c(self.disk.seed, &(at as u64).to_le_bytes());
        let state = crc32c(crc32c(state, &block[..16]), &[0; 4]);
        crc32c(state, &block[20..]) as usize
    }
    /// Give a block of attributes its checksum, and stage it.
    pub fn stage_attributes(&mut self, at: usize, mut block: Vec<u8>) {
        if self.disk.has_sums() {
            let sum = self.attribute_sum(at, &block);
            put32(&mut block, 16, sum);
        }
        self.stage(at, block);
    }

    /// Write what was agreed on. A volume that was checked is clean from then on
    /// if all its errors are gone, and any other must be checked again.
    pub fn commit(&mut self, end: End) -> Result<()> {
        if end == End::Stopped && self.doubtful {
            // Not all is known that is in use, and what was taken may be some of it.
            self.forget();
            self.say("The repairs need blocks that may be in use, so nothing is changed.")?;
        }
        let moved = !self.disk.staged.is_empty()
            || !self.disk.copied.is_empty()
            || !self.changed.is_empty();
        let same = self.disk.sb == self.was && self.copy.is_none();
        if self.looks()
            || end == End::Skipped && !moved && same
            // A copy goes to the place of the first one with all that depends on it.
            || end == End::Stopped && !moved && self.copy.is_some()
        {
            return Ok(());
        }
        self.is_ours()?;
        let state = word(&self.disk.sb, 58);
        let copies = std::mem::take(&mut self.disk.copied);
        let copied = !copies.is_empty();
        let edits = std::mem::take(&mut self.disk.staged);
        let changed = std::mem::take(&mut self.changed);
        self.written += edits.len() * self.disk.size / 1024 + 1;
        if self.log.is_some() {
            let whole = |at: usize| at..at + 1;
            let copies = copies.iter().map(|(&at, &(_, count))| at..at + count);
            let tables = changed.iter();
            let tables = tables.map(|&g| self.disk.descriptor_offset(g) / self.disk.size);
            let edits = edits.keys().copied().chain(tables).map(whole);
            let runs: Vec<_> = copies.chain(self.blank.clone()).chain(edits).collect();
            self.keep(runs)?;
        }
        if moved {
            self.write_marked()?;
        }
        // Whenever this is cut short, each file leads to all that it had: first come
        // the blocks that nothing leads to yet, with copies of what was there before
        // anything else is written, then the inodes, and then the rest.
        let most = (1 << 20) / self.disk.size;
        for (at, (from, count)) in copies {
            for i in (0..count).step_by(most) {
                let bytes = most.min(count - i) * self.disk.size;
                let data = read(self.f, (from + i) * self.disk.size, bytes)?;
                write(self.f, (at + i) * self.disk.size, &data)?;
                self.written += bytes / 1024;
            }
        }
        for range in std::mem::take(&mut self.blank) {
            for at in range.clone().step_by(most) {
                let bytes = most.min(range.end - at) * self.disk.size;
                write(self.f, at * self.disk.size, &vec![0; bytes])?;
                self.written += bytes / 1024;
            }
        }
        // The first block can lie before all groups.
        let (new, edits): (Vec<_>, Vec<_>) = edits
            .into_iter()
            .partition(|&(n, _)| n >= self.disk.first && self.taken.has(n));
        self.write_blocks(new)?;
        if copied {
            settle(self.f)?;
        }
        let mut tables: Vec<_> = (0..self.count()).map(|g| self.group(g).table).collect();
        tables.sort_unstable();
        let (inodes, edits): (Vec<_>, Vec<_>) = edits.into_iter().partition(|&(n, _)| {
            let next = tables.partition_point(|&table| table <= n);
            next > 0 && n < tables[next - 1] + self.disk.table
        });
        self.write_blocks(inodes)?;
        let maps: BTreeSet<_> = (0..self.count())
            .map(|g| self.group(g))
            .flat_map(|group| [group.block_map, group.inode_map])
            .collect();
        let (maps, edits): (Vec<_>, Vec<_>) =
            edits.into_iter().partition(|(n, _)| maps.contains(n));
        self.write_blocks(edits)?;
        self.write_blocks(maps)?;
        for g in changed {
            let (at, len) = (g * self.disk.desc, self.disk.desc);
            write(
                self.f,
                self.disk.descriptor_offset(g),
                &self.table[at..at + len],
            )?;
        }
        settle(self.f)?;
        let sb = &mut self.disk.sb;
        // What was left has the next check run without being asked for.
        let after = match end {
            End::Skipped => state,
            End::Done if self.tally.errors => state & !1,
            End::Done => state & !2 | 1,
            End::Stopped => state | 2,
        };
        put(sb, 58, after);
        if end == End::Done {
            put(sb, 52, 0);
            if !self.tally.errors {
                // No file waits for its end any more.
                put32(sb, 232, 0);
            }
            put32(sb, 64, self.time);
            if long(sb, 76) > 0 {
                sb[0x277] = (self.time >> 32) as u8;
            }
        }
        self.stamp();
        if self.meanwhile.is_some() {
            // Without checksums the volume could be mounted all the time, and no lock on an
            // image keeps a loop device from it. This looks as late as it can.
            self.is_ours()?;
        }
        self.write_superblock()?;
        settle(self.f)
    }
    /// Tell the device about the blocks that nothing uses, if a check found
    /// nothing that it left. A device that does not want to know is no error.
    pub fn discard(&mut self) -> Result<()> {
        if self.looks() || self.tally.errors || self.tally.hidden {
            return Ok(());
        }
        let size = self.disk.size;
        let mut at = self.disk.first;
        while let Some(run) = self.blocks.gap(None, at, self.disk.blocks, usize::MAX) {
            if run.start < at || !crate::make::discard(self.f, run.start * size, run.len() * size) {
                break;
            }
            at = run.end;
            if at >= self.disk.blocks {
                break;
            }
        }
        Ok(())
    }
    /// Write blocks in their order, and wait until they are there. Those that follow
    /// each other are written at once.
    pub fn write_blocks(&mut self, blocks: Vec<(usize, Vec<u8>)>) -> Result<()> {
        if blocks.is_empty() {
            return Ok(());
        }
        self.keep(blocks.iter().map(|&(n, _)| n..n + 1))?;
        let mut run: (usize, Vec<u8>) = (blocks[0].0, Vec::new());
        for (n, block) in blocks {
            let next = run.0 + run.1.len() / self.disk.size;
            if n != next || run.1.len() > 1 << 20 {
                write(self.f, run.0 * self.disk.size, &run.1)?;
                run = (n, Vec::new());
            }
            run.1.extend(block);
        }
        write(self.f, run.0 * self.disk.size, &run.1)?;
        settle(self.f)
    }
    /// Before anything is written: the questions wait for answers, and the image
    /// can be mounted meanwhile.
    pub fn is_ours(&self) -> Result<()> {
        match bu_probe::image_in_use(self.f)? {
            None => Ok(()),
            Some(how) if self.meanwhile.is_some() => Err(Error::other(format!(
                "The image {} by now, and keeps no checksums: run e2fsck -f when it is free, and \
                 then this again",
                how.text()
            ))),
            Some(how) => Err(Error::other(format!(
                "The image {}, and is not changed",
                how.text()
            ))),
        }
    }
    /// Write the superblock with a mark that has the next check run, in case this
    /// one does not come to its end.
    pub fn write_marked(&mut self) -> Result<()> {
        let other = self.meanwhile.clone();
        let sb = other.map(|other| std::mem::replace(&mut self.disk.sb, other));
        let state = word(&self.disk.sb, 58);
        put(&mut self.disk.sb, 58, state & !1 | 2);
        self.write_superblock()?;
        put(&mut self.disk.sb, 58, state);
        if let Some(sb) = sb {
            self.disk.sb = sb;
        }
        settle(self.f)
    }
    /// Note in the superblock when it was written, and how much was.
    pub fn stamp(&mut self) {
        let sb = &mut self.disk.sb;
        put32(sb, 48, self.time);
        let total = long(sb, 0x178) | long(sb, 0x17c) << 32;
        // Older volumes do not count.
        if total != 0 {
            let total = total.saturating_add(self.written + 1);
            put32(sb, 0x178, total);
            put32(sb, 0x17c, total >> 32);
        }
        self.written = 0;
    }
    /// Give the superblock its checksum.
    pub fn seal(&mut self) {
        if self.disk.has_sums() {
            let sum = superblock_sum(&self.disk.sb);
            put32(&mut self.disk.sb, 1020, sum);
        }
    }
    pub fn write_superblock(&mut self) -> Result<()> {
        super::switch::unmark(&mut self.disk.sb);
        self.seal();
        let now = read(self.f, 1024, 1024)?;
        if super::switch::is_marked(&now) {
            self.replace_marked(&now)?;
        }
        let at = 1024 / self.disk.size;
        self.keep([at..at + 1])?;
        write(self.f, 1024, &self.disk.sb)
    }
    /// Have what these blocks hold in the undo file, if there is one.
    pub fn keep(&mut self, runs: impl IntoIterator<Item = std::ops::Range<usize>>) -> Result<()> {
        match &mut self.log {
            Some(log) => log.keep(self.f, self.disk.size, runs),
            None => Ok(()),
        }
    }

    /// The path of a directory, by what is known of it so far. Where the way up
    /// is broken, the numbers of the inodes stand for the names.
    pub fn path(&mut self, dir: usize) -> String {
        let mut path = String::new();
        let mut n = dir;
        let mut seen = BTreeSet::new();
        while n != 2 {
            if !seen.insert(n) {
                return format!("???{path}");
            }
            let Some(parent) = self.above(n) else {
                return format!("???{path}");
            };
            match self.name_in(parent, n) {
                Some(Some(name)) => path = format!("/{}{path}", super::visible(&name)),
                Some(None) => return format!("???{path}"),
                None => return format!("<{parent}>/<{n}>{path}"),
            }
            n = parent;
        }
        if path.is_empty() {
            path.push('/');
        }
        path
    }
    /// What the ".." of a directory says, if it can be read.
    pub fn above(&mut self, n: usize) -> Option<usize> {
        self.scan(n, |e| (e.name == b"..").then_some(e.inode))?
    }
    /// The name that a directory gives an inode, if it can be read, and if it has
    /// one.
    pub fn name_in(&mut self, dir: usize, n: usize) -> Option<Option<Vec<u8>>> {
        self.scan(dir, |e| {
            (e.inode == n && e.name != b"." && e.name != b"..").then(|| e.name.clone())
        })
    }
    /// The first entry of a directory that is what is sought.
    pub fn scan<T>(
        &mut self,
        n: usize,
        mut sought: impl FnMut(&super::super::files::Entry) -> Option<T>,
    ) -> Option<Option<T>> {
        if n == 0 || n > self.inodes() {
            return None;
        }
        let inode = self.inode(n).ok()?;
        let used = word(&inode, 26) != 0 || self.nodes.state(n) & USED != 0;
        if !is_directory(&inode) || !used {
            return None;
        }
        for at in self.data_blocks(&inode, n).ok()? {
            let mut entries = Vec::new();
            let block = self.block(at).ok()?;
            let whole = self.disk.listed(&block, false, &mut entries);
            let found = entries
                .iter()
                .filter(|e| e.inode != 0)
                .find_map(&mut sought);
            if found.is_some() {
                return Some(found);
            }
            whole.ok()?;
        }
        Some(None)
    }
    /// The path that an entry gives an inode.
    pub fn path_of(&mut self, dir: usize, n: usize) -> String {
        let name = match self.name_in(dir, n) {
            Some(Some(name)) => super::visible(&name),
            _ => "???".into(),
        };
        match self.path(dir).as_str() {
            "/" => format!("/{name}"),
            path => format!("{path}/{name}"),
        }
    }
}

/// The fields of a group's descriptor.
pub(super) struct Described<'a>(&'a mut [u8]);
impl Described<'_> {
    /// A number whose upper half lies apart, where there is one.
    fn number(&mut self, low: usize, high: usize, value: usize) {
        put(self.0, low, value & 0xffff);
        if self.0.len() >= 64 {
            put(self.0, high, value >> 16);
        }
    }
    pub fn free_blocks(&mut self, count: usize) {
        self.number(12, 44, count);
    }
    pub fn free_inodes(&mut self, count: usize) {
        self.number(14, 46, count);
    }
    pub fn directories(&mut self, count: usize) {
        self.number(16, 48, count);
    }
    pub fn unused(&mut self, count: usize) {
        self.number(28, 50, count);
    }
    pub fn block_map_sum(&mut self, sum: usize) {
        self.number(24, 56, sum);
    }
    pub fn inode_map_sum(&mut self, sum: usize) {
        self.number(26, 58, sum);
    }
    /// All that is known again of a group whose descriptor is lost. The rest is
    /// counted.
    pub fn anew(&mut self, places: [usize; 3]) {
        self.0.fill(0);
        self.places(places);
    }
    /// Where the bitmaps and the table of inodes are.
    pub fn places(&mut self, places: [usize; 3]) {
        for (i, at) in places.into_iter().enumerate() {
            put32(self.0, 4 * i, at & 0xffff_ffff);
            if self.0.len() >= 64 {
                put32(self.0, 32 + 4 * i, at >> 32);
            }
        }
    }
    pub fn set(&mut self, flags: usize) {
        let now = word(self.0, 18) | flags;
        put(self.0, 18, now);
    }
    pub fn clear(&mut self, flags: usize) {
        let now = word(self.0, 18) & !flags;
        put(self.0, 18, now);
    }
}
