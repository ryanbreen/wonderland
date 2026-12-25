//! Changes that a person asks for by hand, as debugfs makes them: files are
//! written, removed, named, and brought back. All of it stays in memory until the
//! end, except the contents of new files, which go to blocks that nothing uses.
use super::super::files::{attribute_block, has_extents, is_directory, mode, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::copies::{descriptors, flaw, Loaded, Source};
use super::inodes::kind;
use super::maps::{seek, Blocks};
use super::mend::Part;
use super::volume::{End, Volume};
use super::{understood, Mode, Request};
use std::collections::BTreeMap;
use std::ops::Range;

/// The kernel.org ext4 documentation: a directory with more links than this
/// has one, where the volume allows it.
const MOST_LINKS: usize = 64999;
/// How much of a file is read at once.
const STEP: usize = 1 << 20;

fn refuse<T>(text: impl Into<String>) -> Result<T> {
    Err(Error::other(text.into()))
}

pub(in crate::admin) struct Editor<'a> {
    v: Volume<'a>,
    /// Why the volume cannot be changed.
    refused: Option<String>,
    /// The blocks in use were read from the bitmaps.
    loaded: bool,
    /// Nothing at all is written before the end, for a file that can undo it and
    /// has room for so many bytes.
    pub held_back: Option<usize>,
    /// Nothing else used the image when this change began, so that the contents of
    /// files can be written.
    ours: bool,
}
impl<'a> Editor<'a> {
    /// Take a volume that was opened. Without `write`, it can only be looked at.
    pub fn new(f: &'a mut File, disk: Disk, write: bool) -> Result<Self> {
        let mut refused = None;
        let mut table = Vec::new();
        if write {
            match changeable(f, &disk) {
                Ok(found) => table = found,
                Err(e) => refused = Some(reason(&e)),
            }
        }
        let loaded = Loaded {
            disk,
            table,
            copy: None,
            old: false,
        };
        let request = Request::new(Mode::Yes, now()?);
        let mut v = Volume::new(
            f,
            loaded,
            Source::default(),
            request,
            Box::new(|_, _| Ok(true)),
        );
        v.counted = true;
        if write && refused.is_none() {
            v.disk.given = Some(v.table.clone());
        }
        Ok(Self {
            v,
            refused,
            loaded: false,
            held_back: None,
            ours: false,
        })
    }
    /// What a request that only looks needs.
    pub fn view(&mut self) -> (&Disk, &mut File) {
        (&self.v.disk, self.v.f)
    }
    /// Why nothing can be changed.
    pub fn refused(&self) -> Option<&str> {
        self.refused.as_deref()
    }
    /// Change the superblock.
    pub fn superblock(&mut self) -> &mut [u8] {
        &mut self.v.disk.sb
    }
    pub fn inode(&mut self, n: usize) -> Result<Vec<u8>> {
        self.v.inode(n)
    }
    pub fn stage_inode(&mut self, n: usize, inode: Vec<u8>) -> Result<()> {
        self.v.stage_inode(n, inode)
    }
    /// Make a change as a whole, or not at all.
    pub fn change<T>(&mut self, act: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if let Some(why) = &self.refused {
            return refuse(why.clone());
        }
        self.v.time = now()?;
        self.ours = false;
        let sb = self.v.disk.sb.clone();
        let (table, changed) = (self.v.table.clone(), self.v.changed.clone());
        self.v.replaced = Some(BTreeMap::new());
        let done = act(self).and_then(|done| self.undoable(0).map(|()| done));
        let replaced = self.v.replaced.take().unwrap_or_default();
        if done.is_err() {
            for (n, block) in replaced {
                match block {
                    Some(block) => self.v.disk.staged.insert(n, block),
                    None => self.v.disk.staged.remove(&n),
                };
            }
            (self.v.table, self.v.changed, self.v.disk.sb) = (table, changed, sb);
            self.loaded = false;
        }
        self.v.disk.given = Some(self.v.table.clone());
        done
    }
    /// Refuse what the file that can undo the session has no room for, with so many
    /// blocks more. The descriptors and the superblock go there at the end.
    fn undoable(&self, more: usize) -> Result<()> {
        let Some(room) = self.held_back else {
            return Ok(());
        };
        let size = self.v.disk.size;
        let last = self.v.table.len().div_ceil(size) + 2;
        if self.v.disk.staged.len() + more + last > room / size {
            return refuse("the session changes more than e2undo can bring back");
        }
        Ok(())
    }
    /// Learn from the bitmaps which blocks are in use. After a crash they may not
    /// tell, and what they call free may belong to a file.
    fn load(&mut self) -> Result<()> {
        let v = &mut self.v;
        if word(&v.disk.sb, 58) & 3 != 1 {
            return refuse(
                "the file system was not closed cleanly, and its bitmaps may be wrong: run e2fsck first",
            );
        }
        if self.loaded {
            return Ok(());
        }
        v.blocks = Blocks::new(v.disk.first, v.disk.per, v.disk.count);
        for g in 0..v.disk.count {
            let group = v.group(g);
            let map = v.disk.block_map(v.f, g, &group)?;
            let span = v.disk.span(g);
            let mut at = seek(&map, 0, span.len(), true);
            while at < span.len() {
                let end = seek(&map, at, span.len(), false);
                v.blocks.claim(span.start + at, end - at, |_| {});
                at = seek(&map, end, span.len(), true);
            }
            for own in v.own(g) {
                v.blocks.claim(own.start, own.len(), |_| {});
            }
        }
        self.loaded = true;
        Ok(())
    }
    /// Whether the bitmap says that an inode is in use.
    pub fn in_use(&mut self, n: usize) -> Result<bool> {
        let (g, i) = ((n - 1) / self.v.disk.ipg, (n - 1) % self.v.disk.ipg);
        let group = self.v.group(g);
        Ok(bit(&self.v.disk.inode_map(self.v.f, g, &group)?, i))
    }
    /// An inode that the volume keeps for a purpose of its own is no file.
    fn ordinary(&mut self, n: usize) -> Result<()> {
        if n < self.v.first_inode() || self.v.orphan_file() == Some(n) {
            return refuse(format!("inode {n} belongs to the file system itself"));
        }
        Ok(())
    }
    /// Take an inode that nothing uses, in the group of another one or after it.
    fn take(&mut self, near: usize, directory: bool) -> Result<usize> {
        self.load()?;
        let ipg = self.v.disk.ipg;
        let start = (near - 1) / ipg;
        for g in (start..self.v.count()).chain(0..start) {
            let group = self.v.group(g);
            if group.free_inodes == 0 {
                continue;
            }
            let map = self.v.disk.inode_map(self.v.f, g, &group)?;
            let first = self.v.first_inode().saturating_sub(g * ipg + 1);
            let i = seek(&map, first, ipg, false);
            if i < ipg {
                self.mark(g * ipg + i + 1, directory)?;
                return Ok(g * ipg + i + 1);
            }
        }
        refuse("Could not allocate inode in ext2 filesystem ")
    }
    /// Have the bitmap and the counts say that an inode is in use. Those before it
    /// that were never used may hold what was on the disk before.
    fn mark(&mut self, n: usize, directory: bool) -> Result<()> {
        let (g, i) = ((n - 1) / self.v.disk.ipg, (n - 1) % self.v.disk.ipg);
        let group = self.v.group(g);
        if group.expected.is_some() {
            let known = if group.says(INODES_UNUSED) {
                0
            } else {
                self.v.disk.ipg.saturating_sub(group.unused)
            };
            for k in known..i {
                let (block, at) = self.v.inode_place(g * self.v.disk.ipg + k + 1);
                let mut data = self.v.block(block)?;
                data[at..at + self.v.disk.inode_bytes()].fill(0);
                self.v.stage(block, data);
            }
        }
        self.v.take_inode(n, directory)
    }
    /// The inode of a directory that can get a name.
    fn directory(&mut self, n: usize) -> Result<Vec<u8>> {
        let inode = self.v.inode(n)?;
        if !is_directory(&inode) {
            return refuse("Ext2 inode is not a directory ");
        }
        if !self.in_use(n)? {
            return refuse(format!("the directory with the inode {n} was removed"));
        }
        Ok(inode)
    }
    /// Give an inode a name.
    pub fn name(&mut self, dir: usize, name: &[u8], n: usize) -> Result<()> {
        self.directory(dir)?;
        self.load()?;
        if name.is_empty() || name.len() > 255 || name.contains(&b'/') || name.contains(&0) {
            return refuse("this cannot be the name of a file");
        }
        let kind = kind(&self.v.inode(n)?);
        if !self.v.add_entry(dir, name, n, kind)? {
            return refuse("No free space in the directory ");
        }
        Ok(())
    }
    /// Take a name away. Its place goes to the entry before it, so that what is
    /// left of it can still be found.
    pub fn unname(&mut self, dir: usize, name: &[u8]) -> Result<()> {
        let inode = self.directory(dir)?;
        let seed = self.v.seed(dir, &inode);
        for at in self.v.data_blocks(&inode, dir)? {
            let mut b = self.v.block(at)?;
            let (mut i, mut before) = (0, None);
            while let Some((n, length, len)) = super::folders::entry(&b, i) {
                if n != 0 && b[i + 8..i + 8 + len] == *name {
                    match before {
                        Some(before) => put(&mut b, before + 4, i + length - before & 0xffff),
                        None => put32(&mut b, i, 0),
                    }
                    self.v.stage_page(at, b, seed);
                    return Ok(());
                }
                before = Some(i);
                i += length;
            }
        }
        Err(bad())
    }
    /// Change how many links a directory has, by one.
    fn count_folder(&mut self, n: usize, more: bool) -> Result<()> {
        let links = word(&self.v.inode(n)?, 26);
        let many = self.v.disk.restrict() & MANY_FOLDERS != 0;
        let links = match (links, more) {
            // This one has more than it can count.
            (1, _) if many => 1,
            (MOST_LINKS.., true) if many => 1,
            (MOST_LINKS.., true) => return refuse("Too many links"),
            (_, true) => links + 1,
            (_, false) => links.saturating_sub(1),
        };
        self.v.edit_inode(n, |inode| put(inode, 26, links))
    }
    /// Look for free blocks from the group of an inode on.
    fn near(&mut self, n: usize) {
        self.v.near = self.v.disk.span((n - 1) / self.v.disk.ipg).start;
    }
    pub fn make_directory(&mut self, dir: usize, name: &[u8]) -> Result<usize> {
        self.directory(dir)?;
        let n = self.take(dir, true)?;
        self.near(n);
        let at = self.v.fresh(1)?.start;
        let inode = self.v.new_folder(at, 0o755);
        self.v.empty_folder(n, at, dir, &inode);
        self.v.stage_inode(n, inode)?;
        self.name(dir, name, n)?;
        self.count_folder(dir, true)?;
        Ok(n)
    }
    /// Make a file of any other kind, with what it holds, and tell its inode.
    pub fn make_file(
        &mut self,
        dir: usize,
        name: &[u8],
        mode: usize,
        contents: &mut dyn Read,
    ) -> Result<usize> {
        self.directory(dir)?;
        let n = self.take(dir, false)?;
        self.v.stage_inode(n, self.v.new_inode(mode, 1, 0))?;
        self.near(n);
        self.fill(n, contents)?;
        self.name(dir, name, n)?;
        Ok(n)
    }
    /// Make a file that is all in its inode: a device, a pipe, or a short link.
    pub fn make_node(
        &mut self,
        dir: usize,
        name: &[u8],
        mode: usize,
        data: &[u8],
        size: usize,
    ) -> Result<usize> {
        self.directory(dir)?;
        let n = self.take(dir, false)?;
        let mut inode = self.v.new_inode(mode, 1, size);
        put32(&mut inode, 32, 0);
        inode[40..100].fill(0);
        inode[40..40 + data.len()].copy_from_slice(data);
        self.v.stage_inode(n, inode)?;
        self.name(dir, name, n)?;
        Ok(n)
    }
    /// Write what a new file holds. Blocks of zeros become holes.
    fn fill(&mut self, n: usize, contents: &mut dyn Read) -> Result<()> {
        let size = self.v.disk.size;
        let extents = has_extents(&self.v.inode(n)?);
        let per = size / 4;
        let most = if extents {
            u32::MAX as usize
        } else {
            12 + per + per.pow(2) + per.pow(3)
        };
        let mut parts: Vec<Part> = Vec::new();
        let (mut first, mut length) = (0, 0);
        let mut buffer = vec![0; STEP];
        loop {
            let mut len = 0;
            while len < STEP {
                match contents.read(&mut buffer[len..]) {
                    Ok(0) => break,
                    Ok(more) => len += more,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            buffer[len..].fill(0);
            length += len;
            let count = len.div_ceil(size);
            if first + count > most {
                return refuse("File too large");
            }
            let holds = |i: usize| buffer[i * size..(i + 1) * size].iter().any(|&b| b != 0);
            let mut i = 0;
            while i < count {
                if !holds(i) {
                    i += 1;
                    continue;
                }
                let end = (i + 1..count).find(|&i| !holds(i)).unwrap_or(count);
                let blocks = if extents {
                    self.v.fresh(end - i)?
                } else {
                    self.v.fresh_low(end - i)?
                };
                self.put(blocks.start, &buffer[i * size..(i + blocks.len()) * size])?;
                parts.push(Part {
                    first: Some(first + i),
                    block: blocks.start,
                    count: blocks.len(),
                    unwritten: false,
                    leads: None,
                });
                i += blocks.len();
            }
            first += count;
            if len < STEP {
                break;
            }
        }
        self.v.edit_inode(n, |inode| {
            put32(inode, 4, length & 0xffff_ffff);
            put32(inode, 108, length >> 32);
        })?;
        self.v.remake(n, &parts, Vec::new(), true)?;
        if length >> 31 != 0 {
            let features = self.v.disk.restrict() | LARGE_FILE;
            put32(&mut self.v.disk.sb, 100, features);
        }
        Ok(())
    }
    /// Write the contents of a file to blocks that were free, unless a file that is
    /// still on the disk had one of them.
    fn put(&mut self, at: usize, data: &[u8]) -> Result<()> {
        let size = self.v.disk.size;
        let count = data.len() / size;
        if self.held_back.is_some() || (at..at + count).any(|n| self.v.spared.has(n)) {
            self.undoable(count)?;
            for (i, block) in data.chunks_exact(size).enumerate() {
                self.v.stage(at + i, block.to_vec());
            }
            return Ok(());
        }
        if !self.ours {
            self.v.is_ours()?;
            self.ours = true;
        }
        write(self.v.f, at * size, data)
    }
    /// Have an inode and its blocks be free. What it says of them stays, so that it
    /// can be brought back while nothing else uses them.
    pub fn release(&mut self, n: usize) -> Result<()> {
        self.ordinary(n)?;
        let mut inode = self.v.inode(n)?;
        let mut blocks = Vec::new();
        for run in self.v.disk.map(self.v.f, n, &inode)? {
            blocks.extend(run.block..run.block + run.count);
        }
        let at = attribute_block(&inode);
        if at != 0 {
            let mut block = self.v.block(at)?;
            if long(&block, 0) != ATTRIBUTES {
                return refuse(format!("the block {at} with the attributes is damaged"));
            }
            match long(&block, 4) {
                0 | 1 => blocks.push(at),
                users => {
                    put32(&mut block, 4, users - 1);
                    self.v.stage_attributes(at, block);
                }
            }
        }
        if !self.v.free_blocks(&mut blocks)? || !self.v.free_inode(n, is_directory(&inode))? {
            return refuse(format!(
                "the bitmaps do not fit inode {n}: run e2fsck first"
            ));
        }
        for at in blocks {
            self.v.spared.claim(at, 1, |_| {});
            if self.loaded {
                self.v.blocks.release(at);
            }
        }
        put32(&mut inode, 20, self.v.time);
        self.v.stage_inode(n, inode)
    }
    /// Take one link from a file, and free it with the last one. The answer says
    /// whether that was so.
    pub fn unlink(&mut self, n: usize) -> Result<bool> {
        self.ordinary(n)?;
        let left = word(&self.v.inode(n)?, 26).saturating_sub(1);
        self.v.edit_inode(n, |inode| put(inode, 26, left))?;
        if left == 0 {
            self.release(n)?;
        }
        Ok(left == 0)
    }
    /// Remove a directory that holds nothing, whose name is gone already.
    pub fn remove_directory(&mut self, above: usize, n: usize) -> Result<()> {
        self.v.edit_inode(n, |inode| put(inode, 26, 0))?;
        self.release(n)?;
        self.count_folder(above, false)
    }
    /// Bring a deleted file back, under a name if there is one. Nothing else may
    /// have what it had.
    pub fn restore(&mut self, n: usize, place: Option<(usize, &[u8])>) -> Result<()> {
        self.ordinary(n)?;
        self.load()?;
        let mut inode = self.v.inode(n)?;
        let folder = is_directory(&inode);
        if self.in_use(n)? || !matches!(mode(&inode) >> 12, 1 | 2 | 4 | 6 | 8 | 10 | 12) {
            return refuse("Inode is not marked as deleted");
        }
        let mut runs: Vec<Range<usize>> = self
            .v
            .disk
            .map(self.v.f, n, &inode)?
            .iter()
            .map(|run| run.block..run.block + run.count)
            .collect();
        let at = attribute_block(&inode);
        if at != 0 {
            let mut block = self.v.block(at)?;
            if long(&block, 0) != ATTRIBUTES {
                return refuse(format!("block {at} is in use by another file now"));
            }
            if at < self.v.disk.first || !self.v.blocks.has(at) {
                runs.push(at..at + 1);
            } else {
                // Files with the same attributes share the block.
                let users = long(&block, 4) + 1;
                put32(&mut block, 4, users);
                self.v.stage_attributes(at, block);
            }
        }
        for run in runs {
            if run.start < self.v.disk.first {
                return Err(bad());
            }
            if let Some(used) = self.v.blocks.within(run.clone()).first() {
                return refuse(format!(
                    "block {} is in use by another file now",
                    used.start
                ));
            }
            self.v.blocks.claim(run.start, run.len(), |_| {});
            let mut at = run.start;
            while at < run.end {
                let g = (at - self.v.disk.first) / self.v.disk.per;
                let end = run.end.min(self.v.disk.span(g).end);
                self.v.enter(at..end, true)?;
                at = end;
            }
        }
        self.mark(n, folder)?;
        put32(&mut inode, 20, 0);
        put(&mut inode, 26, if folder { 2 } else { 1 });
        self.v.stage_inode(n, inode)?;
        if let Some((dir, name)) = place {
            self.name(dir, name, n)?;
            if folder {
                self.lead_up(n, dir)?;
                self.count_folder(dir, true)?;
            }
        }
        Ok(())
    }
    /// Have the ".." of a directory name another one.
    fn lead_up(&mut self, n: usize, above: usize) -> Result<()> {
        let inode = self.v.inode(n)?;
        let at = *self.v.data_blocks(&inode, n)?.first().ok_or_else(bad)?;
        let mut b = self.v.block(at)?;
        if b[18] != 2 || b[20..22] != *b".." {
            return Err(bad());
        }
        put32(&mut b, 12, above);
        let seed = self.v.seed(n, &inode);
        self.v.stage_page(at, b, seed);
        Ok(())
    }
    /// Write all changes. `save` gets them first, by blocks, with the superblock
    /// that is there afterwards.
    pub fn finish(mut self, save: Option<&mut Save>) -> Result<()> {
        if self.refused.is_some() {
            return Ok(());
        }
        let Some(save) = save else {
            return self.v.commit(End::Skipped);
        };
        if !self.v.is_changed() {
            return Ok(());
        }
        self.v.is_ours()?;
        self.v.time = now()?;
        let size = self.v.disk.size;
        for g in std::mem::take(&mut self.v.changed) {
            let at = self.v.disk.descriptor_offset(g);
            let mut block = self.v.block(at / size)?;
            let len = self.v.disk.desc;
            block[at % size..at % size + len].copy_from_slice(&self.v.table[g * len..][..len]);
            self.v.stage(at / size, block);
        }
        self.v.written = self.v.disk.staged.len() * size / 1024;
        self.v.stamp();
        self.v.seal();
        let sb = self.v.disk.sb.clone();
        let mut block = self.v.block(1024 / size)?;
        block[1024 % size..][..1024].copy_from_slice(&sb);
        self.v.stage(1024 / size, block);
        let blocks = std::mem::take(&mut self.v.disk.staged);
        save(self.v.f, size, &blocks, &sb)?;
        // The superblock comes last.
        for (at, data) in blocks.into_iter().rev() {
            write(self.v.f, at * size, &data)?;
        }
        self.v.f.sync_all()
    }
}
pub(in crate::admin) type Save<'a> =
    dyn FnMut(&mut File, usize, &BTreeMap<usize, Vec<u8>>, &[u8]) -> Result<()> + 'a;

/// The descriptors of a volume that can be changed as it is.
fn changeable(f: &mut File, disk: &Disk) -> Result<Vec<u8>> {
    understood(&disk.sb)?;
    if disk.incompat() & NEEDS_RECOVERY != 0 {
        return refuse(
            "the journal holds changes that are not in their places yet: run e2fsck first",
        );
    }
    let table = descriptors(f, disk, None)?;
    if let Some(what) = flaw(disk, &table) {
        return refuse(format!("Corrupt group descriptor: bad block for {what}"));
    }
    for (g, bytes) in table.chunks_exact(disk.desc).enumerate() {
        let group = disk.described(g, bytes);
        if !disk.unchecked && group.expected.is_some_and(|sum| sum != group.sum) {
            return refuse(format!(
                "the descriptor of group {g} is damaged: run e2fsck first"
            ));
        }
    }
    Ok(table)
}

#[test]
fn a_session_stays_within_what_can_be_undone() {
    let (mut f, _, _) = super::tests::volume("undoable");
    let disk = Disk::open(&mut f, How::default()).unwrap();
    let mut ed = Editor::new(&mut f, disk, true).unwrap();
    ed.held_back = Some(64 << 10);
    let mut make = |name: &[u8], size| {
        let data = vec![b'x'; size];
        ed.change(|ed| ed.make_file(2, name, 0o100644, &mut &data[..]))
            .is_ok()
    };
    assert!(make(b"one", 30 << 10));
    assert!(!make(b"two", 30 << 10));
    assert!(make(b"three", 10 << 10));
    let mut saved = 0;
    let mut save = |_: &mut File, size, blocks: &BTreeMap<_, _>, _: &[u8]| {
        saved = size * blocks.len();
        Ok(())
    };
    ed.finish(Some(&mut save)).unwrap();
    assert!((40 << 10..=64 << 10).contains(&saved));
}
