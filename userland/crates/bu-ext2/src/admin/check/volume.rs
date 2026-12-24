//! The volume under a check: what it holds, and what the repairs will change.
//! Nothing is written before the end, except what the journal holds.
use super::super::files::is_directory;
use super::super::layout::*;
use super::super::*;
use super::maps::{Blocks, Inodes, USED};
use super::{Census, Event, Halt, Mode, Problem, Tell};
use crate::crc::{crc32c, inode_sum};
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
pub(super) struct Volume<'a> {
    pub f: &'a mut File,
    pub disk: Disk,
    /// The superblock as it was read.
    was: Vec<u8>,
    /// The descriptors of all groups.
    pub table: Vec<u8>,
    /// The groups whose descriptors change.
    pub changed: BTreeSet<usize>,
    pub time: usize,
    pub mode: Mode,
    pub tell: Tell<'a>,
    pub label: Vec<u8>,
    pub tally: Tally,
    /// How many KiB were written before the end.
    pub written: usize,

    pub blocks: Blocks,
    /// The blocks that more than one thing uses.
    pub twice: Blocks,
    pub nodes: Inodes,
    /// In the order of their inodes.
    pub folders: Vec<Folder>,
    pub pages: Vec<Page>,
    pub shared: BTreeMap<usize, Shared>,
    /// Which types the names of each inode give, once that is asked.
    pub named: Option<Vec<u8>>,
    /// Directories with names that may have changed without a trace.
    pub unsure: BTreeSet<usize>,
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
    pub census: Census,
}
impl<'a> Volume<'a> {
    pub fn new(
        f: &'a mut File,
        disk: Disk,
        mode: Mode,
        time: usize,
        tell: Tell<'a>,
    ) -> Result<Self> {
        let table = descriptors(f, &disk)?;
        let label = disk.sb[120..136]
            .split(|&b| b == 0)
            .next()
            .unwrap()
            .to_vec();
        Ok(Self {
            blocks: Blocks::new(disk.first, disk.per, disk.count),
            twice: Blocks::new(disk.first, disk.per, disk.count),
            nodes: Inodes::new(disk.ipg, disk.count),
            folders: Vec::new(),
            pages: Vec::new(),
            shared: BTreeMap::new(),
            named: None,
            unsure: BTreeSet::new(),
            again: BTreeSet::new(),
            lost: None,
            given: None,
            reached: Vec::new(),
            large: false,
            fragmented: 0,
            census: Census::default(),
            was: disk.sb.clone(),
            f,
            disk,
            table,
            changed: BTreeSet::new(),
            time,
            mode,
            tell,
            label,
            tally: Tally::default(),
            written: 0,
        })
    }
    /// Read the volume again, after the journal changed it.
    pub fn reload(&mut self) -> Result<()> {
        let any = How {
            any: true,
            ..How::default()
        };
        self.disk = Disk::open(self.f, any)?;
        self.table = descriptors(self.f, &self.disk)?;
        self.was = self.disk.sb.clone();
        self.restart();
        Ok(())
    }
    /// Leave the volume as it was after the replay of its journal.
    pub fn forget(&mut self) {
        self.disk.staged.clear();
        self.changed.clear();
        let done = self.disk.incompat() & NEEDS_RECOVERY == 0;
        self.disk.sb = self.was.clone();
        if done {
            let incompat = self.disk.incompat() & !NEEDS_RECOVERY;
            put32(&mut self.disk.sb, 96, incompat);
        }
        (self.tally.modified, self.tally.repaired) = (false, false);
    }
    /// Forget what was found, to check again from the start.
    pub fn restart(&mut self) {
        let disk = &self.disk;
        self.blocks = Blocks::new(disk.first, disk.per, disk.count);
        self.twice = Blocks::new(disk.first, disk.per, disk.count);
        self.nodes = Inodes::new(disk.ipg, disk.count);
        self.folders.clear();
        self.pages.clear();
        self.shared.clear();
        self.named = None;
        self.unsure.clear();
        self.again.clear();
        self.lost = None;
        self.given = None;
        self.reached.clear();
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
        (self.disk.compat() & ORPHAN_FILE != 0).then(|| long(&self.disk.sb, 0x280))
    }
    pub fn group(&self, g: usize) -> Group {
        let at = g * self.disk.desc;
        self.disk.described(g, &self.table[at..at + self.disk.desc])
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
        self.disk.block(self.f, n)
    }
    /// Blocks that follow each other, with the repairs that they will get.
    pub fn run(&mut self, first: usize, count: usize) -> Result<Vec<u8>> {
        if first
            .checked_add(count)
            .is_none_or(|end| end > self.disk.blocks)
        {
            return Err(bad());
        }
        let size = self.disk.size;
        let mut data = read(self.f, first * size, count * size)?;
        for (n, block) in self.disk.staged.range(first..first + count) {
            data[(n - first) * size..(n - first + 1) * size].copy_from_slice(block);
        }
        Ok(data)
    }
    pub fn stage(&mut self, n: usize, block: Vec<u8>) {
        debug_assert_eq!(block.len(), self.disk.size);
        self.disk.staged.insert(n, block);
    }
    /// The block that holds an inode, and the place in it.
    fn inode_place(&self, n: usize) -> (usize, usize) {
        let i = (n - 1) % self.disk.ipg * self.disk.inode_bytes();
        let table = self.group((n - 1) / self.disk.ipg).table;
        (table + i / self.disk.size, i % self.disk.size)
    }
    pub fn inode(&mut self, n: usize) -> Result<Vec<u8>> {
        let (block, at) = self.inode_place(n);
        let end = at + self.disk.inode_bytes();
        Ok(self.block(block)?[at..end].to_vec())
    }
    /// Give an inode its checksum, and stage it.
    pub fn stage_inode(&mut self, n: usize, mut inode: Vec<u8>) -> Result<()> {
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
    pub fn folder(&self, n: usize) -> Option<usize> {
        self.folders.binary_search_by_key(&n, |d| d.node).ok()
    }

    /// Say what is wrong, and ask whether to repair it.
    pub fn ask(&mut self, problem: Problem) -> Result<bool> {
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
        (self.tell)(&self.label, Event::Settled(text, done)).map(|_| ())
    }
    pub fn pass(&mut self, n: u8) -> Result<()> {
        (self.tell)(&self.label, Event::Pass(n)).map(|_| ())
    }
    pub fn say(&mut self, text: &str) -> Result<()> {
        (self.tell)(&self.label, Event::Line(text)).map(|_| ())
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
        let moved = !self.disk.staged.is_empty() || !self.changed.is_empty();
        if self.looks() || end == End::Skipped && !moved && self.disk.sb == self.was {
            return Ok(());
        }
        self.is_ours()?;
        let state = word(&self.disk.sb, 58);
        let edits = std::mem::take(&mut self.disk.staged);
        let changed = std::mem::take(&mut self.changed);
        self.written += edits.len() * self.disk.size / 1024 + 1;
        if moved {
            self.write_marked()?;
        }
        // Blocks that follow each other are written at once.
        let mut run: (usize, Vec<u8>) = (0, Vec::new());
        for (n, block) in edits {
            let next = run.0 + run.1.len() / self.disk.size;
            if n != next || run.1.len() > 1 << 20 {
                write(self.f, run.0 * self.disk.size, &run.1)?;
                run = (n, Vec::new());
            }
            run.1.extend(block);
        }
        write(self.f, run.0 * self.disk.size, &run.1)?;
        for g in changed {
            let (at, len) = (g * self.disk.desc, self.disk.desc);
            write(
                self.f,
                self.disk.descriptor_offset(g),
                &self.table[at..at + len],
            )?;
        }
        self.f.sync_all()?;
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
        self.write_superblock()?;
        self.f.sync_all()
    }
    /// Before anything is written: the questions wait for answers, and the image
    /// can be mounted meanwhile.
    pub fn is_ours(&self) -> Result<()> {
        match bu_probe::image_in_use(self.f)? {
            None => Ok(()),
            Some(how) => Err(Error::other(format!(
                "The image {}, and is not changed",
                how.text()
            ))),
        }
    }
    /// Write the superblock with a mark that has the next check run, in case this
    /// one does not come to its end.
    pub fn write_marked(&mut self) -> Result<()> {
        let state = word(&self.disk.sb, 58);
        put(&mut self.disk.sb, 58, state & !1 | 2);
        self.write_superblock()?;
        put(&mut self.disk.sb, 58, state);
        self.f.sync_all()
    }
    /// Note in the superblock when it was written, and how much was.
    pub fn stamp(&mut self) {
        let sb = &mut self.disk.sb;
        put32(sb, 48, self.time);
        let total = long(sb, 0x178) | long(sb, 0x17c) << 32;
        // Older volumes do not count.
        if total != 0 {
            let total = total + self.written + 1;
            put32(sb, 0x178, total);
            put32(sb, 0x17c, total >> 32);
        }
        self.written = 0;
    }
    pub fn write_superblock(&mut self) -> Result<()> {
        if self.disk.has_sums() {
            let sum = superblock_sum(&self.disk.sb);
            put32(&mut self.disk.sb, 1020, sum);
        }
        write(self.f, 1024, &self.disk.sb)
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
        let runs = self.disk.map(self.f, n, &inode).ok()?;
        for run in runs {
            let super::super::files::Use::Data(_) = run.place else {
                continue;
            };
            for i in 0..run.count {
                let mut entries = Vec::new();
                let block = self.block(run.block + i).ok()?;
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

/// The descriptors of all groups. Those that follow each other are read at once.
fn descriptors(f: &mut File, disk: &Disk) -> Result<Vec<u8>> {
    let each = disk.size / disk.desc;
    let mut table = Vec::new();
    let mut g = 0;
    while g < disk.count {
        let at = disk.descriptor_offset(g);
        let mut end = (g + each).min(disk.count);
        while end < disk.count && disk.descriptor_offset(end) == at + (end - g) * disk.desc {
            end = (end + each).min(disk.count);
        }
        table.extend(read(f, at, (end - g) * disk.desc)?);
        g = end;
    }
    Ok(table)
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
    pub fn clear(&mut self, flags: usize) {
        let now = word(self.0, 18) & !flags;
        put(self.0, 18, now);
    }
}
