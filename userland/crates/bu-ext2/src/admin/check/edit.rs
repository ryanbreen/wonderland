//! Changes that a person asks for by hand, as debugfs makes them: files are
//! written, removed, named, and brought back. All of it stays in memory until the
//! end, except the contents of new files, which go to blocks that nothing uses.
use super::super::files::{attribute_block, has_extents, is_directory, mode, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::copies::{descriptors, flaw, Loaded, Source};
use super::inodes::kind;
use super::maps::seek;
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

pub(super) fn refuse<T>(text: impl Into<String>) -> Result<T> {
    Err(Error::other(text.into()))
}

pub(in crate::admin) struct Editor<'a> {
    pub(super) v: Volume<'a>,
    /// Why the volume cannot be changed.
    refused: Option<String>,
    /// That is only because the journal was not replayed.
    waits: bool,
    /// The blocks in use were read from the bitmaps.
    loaded: bool,
    /// Nothing else used the image when this change began, so that the contents of
    /// files can be written.
    ours: bool,
    /// Bytes that are written after all others, by where they are.
    pub(super) late: Vec<(usize, Vec<u8>)>,
    /// The bytes of the superblock and of the descriptors that were asked for and are not in
    /// use before the end.
    pub(super) asked: BTreeMap<usize, u8>,
    pub(super) asked_groups: BTreeMap<usize, u8>,
}
impl<'a> Editor<'a> {
    /// Take a volume that was opened. Without `write`, it can only be looked at.
    pub fn new(
        f: &'a mut File,
        disk: Disk,
        write: bool,
        log: Option<&'a mut Undo>,
    ) -> Result<Self> {
        let (mut refused, mut waits) = (None, false);
        let mut table = Vec::new();
        if write {
            match changeable(f, &disk) {
                Ok(found) => table = found,
                Err(e) => {
                    refused = Some(reason(&e));
                    if disk.saved.is_none() && disk.incompat() & NEEDS_RECOVERY != 0 {
                        if let Ok(found) = sound_table(f, &disk) {
                            (table, waits) = (found, true);
                        }
                    }
                }
            }
        }
        if table.is_empty() {
            // It is only looked at.
            table = descriptors(f, &disk, None).unwrap_or_else(|_| vec![0; disk.count * disk.desc]);
        }
        let loaded = Loaded {
            disk,
            table,
            copy: None,
            old: false,
            switch: None,
            given_up: false,
        };
        let request = Request {
            log,
            ..Request::new(Mode::Yes, now()?)
        };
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
            waits,
            loaded: false,
            ours: false,
            late: Vec::new(),
            asked: BTreeMap::new(),
            asked_groups: BTreeMap::new(),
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
    /// What is known of the blocks in use counts no more.
    pub(super) fn forget_blocks(&mut self) {
        self.loaded = false;
    }
    pub(super) fn may_change(&self) -> Result<()> {
        match &self.refused {
            Some(why) => refuse(why.clone()),
            None => Ok(()),
        }
    }
    /// Whether something can be written to the journal, which holds something already where
    /// nothing else can be changed.
    pub(super) fn may_write_log(&self) -> Result<()> {
        if self.waits {
            return Ok(());
        }
        self.may_change()
    }
    /// Make a change as a whole, or not at all.
    pub fn change<T>(&mut self, act: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.may_change()?;
        self.v.time = now()?;
        self.ours = false;
        let sb = self.v.disk.sb.clone();
        let (table, changed) = (self.v.table.clone(), self.v.changed.clone());
        let odd = self.v.disk.odd.clone();
        self.v.replaced = Some(BTreeMap::new());
        let done = act(self);
        let replaced = self.v.replaced.take().unwrap_or_default();
        if done.is_err() {
            for (n, block) in replaced {
                match block {
                    Some(block) => self.v.disk.staged.insert(n, block),
                    None => self.v.disk.staged.remove(&n),
                };
            }
            (self.v.table, self.v.changed, self.v.disk.sb) = (table, changed, sb);
            self.v.disk.odd = odd;
            self.loaded = false;
        }
        self.v.disk.given = Some(self.v.table.clone());
        done
    }
    /// Learn from the bitmaps which blocks are in use. After a crash they may not
    /// tell, and what they call free may belong to a file.
    pub(super) fn load(&mut self) -> Result<()> {
        if self.loaded {
            return Ok(());
        }
        let v = &mut self.v;
        if word(&v.disk.sb, 58) & 3 != 1 {
            return refuse(
                "the file system was not closed cleanly, and its bitmaps may be wrong: run e2fsck first",
            );
        }
        v.learn_blocks()?;
        self.loaded = true;
        Ok(())
    }
    /// Whether the bitmap says that an inode is in use.
    pub fn in_use(&mut self, n: usize) -> Result<bool> {
        self.v.is_in_use(n)
    }
    /// An inode that the volume keeps for a purpose of its own is no file.
    pub(super) fn ordinary(&mut self, n: usize) -> Result<()> {
        if n < self.v.first_inode() || self.v.is_kept(n) {
            return refuse(format!("inode {n} belongs to the file system itself"));
        }
        Ok(())
    }
    /// Take an inode that nothing uses, in the group of another one or after it.
    pub(super) fn take(&mut self, near: usize, directory: bool) -> Result<usize> {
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
                self.v.use_inode(g * ipg + i + 1, directory)?;
                return Ok(g * ipg + i + 1);
            }
        }
        refuse("Could not allocate inode in ext2 filesystem ")
    }
    /// The inode of a directory that can get a name.
    pub(super) fn directory(&mut self, n: usize) -> Result<Vec<u8>> {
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
                    self.v.stage_page(at, b, seed)?;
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
    pub(super) fn near(&mut self, n: usize) {
        self.v.near = self.v.disk.span((n - 1) / self.v.disk.ipg).start;
    }
    pub fn make_directory(&mut self, dir: usize, name: &[u8]) -> Result<usize> {
        self.directory(dir)?;
        let n = self.take(dir, true)?;
        self.near(n);
        let at = self.v.fresh(1)?.start;
        let inode = self.v.new_folder(at, 0o755);
        self.v.empty_folder(n, at, dir, &inode)?;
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
                let blocks = self.place(parts.last(), first + i, end - i, extents)?;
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
    /// Blocks for what follows the last blocks of a file, or a part of it. In a cluster they
    /// have the same place as in the file.
    pub(super) fn place(
        &mut self,
        last: Option<&Part>,
        first: usize,
        want: usize,
        extents: bool,
    ) -> Result<Range<usize>> {
        let ratio = self.v.disk.ratio;
        let off = first % ratio;
        if let Some(Part {
            first: Some(before),
            block,
            count,
            ..
        }) = last
        {
            if (before + count - 1) / ratio == first / ratio {
                let at = self.v.cluster(block + count - 1) + off;
                return Ok(at..at + want.min(ratio - off));
            }
        }
        let found = if extents {
            self.v.fresh(off + want)?
        } else {
            self.v.fresh_low(off + want)?
        };
        Ok(found.start + off..found.end)
    }
    /// Write the contents of a file to blocks that were free, unless a file that is
    /// still on the disk had one of them.
    pub(super) fn put(&mut self, at: usize, data: &[u8]) -> Result<()> {
        let size = self.v.disk.size;
        let count = data.len() / size;
        if (at..at + count).any(|n| self.v.spared.has(n)) {
            for (i, block) in data.chunks_exact(size).enumerate() {
                self.v.stage(at + i, block.to_vec());
            }
            return Ok(());
        }
        if !self.ours {
            self.v.is_ours()?;
            self.ours = true;
        }
        self.v.keep([at..at + count])?;
        write(self.v.f, at * size, data)
    }
    /// Have an inode and its blocks be free. What it says of them stays, so that it
    /// can be brought back while nothing else uses them.
    pub fn release(&mut self, n: usize) -> Result<()> {
        self.ordinary(n)?;
        self.v.release_file(n, self.loaded)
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
        self.v.use_inode(n, folder)?;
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
        self.v.stage_page(at, b, seed)?;
        Ok(())
    }
    /// Write all changes.
    pub fn finish(mut self) -> Result<()> {
        if self.refused.is_some() {
            return Ok(());
        }
        let v = &mut self.v;
        if v.disk.restrict() & QUOTA != 0 && !v.disk.staged.is_empty() {
            // The files of quota do not count what was changed by hand.
            let state = word(&v.disk.sb, 58) & !1;
            put(&mut v.disk.sb, 58, state);
        }
        self.v.commit(End::Skipped)?;
        self.write_asked()
    }
}

/// The descriptors of a volume that can be changed as it is.
fn changeable(f: &mut File, disk: &Disk) -> Result<Vec<u8>> {
    if disk.saved.is_some() {
        return refuse("this is an image of the metadata alone");
    }
    if disk.restrict() & SHARED_BLOCKS != 0 {
        return refuse("files share blocks: run e2fsck -E unshare_blocks first");
    }
    if disk.incompat() & NEEDS_RECOVERY != 0 {
        return refuse(
            "the journal holds changes that are not in their places yet: run e2fsck first",
        );
    }
    sound_table(f, disk)
}
/// The descriptors, if all of them can be right.
fn sound_table(f: &mut File, disk: &Disk) -> Result<Vec<u8>> {
    understood(&disk.sb)?;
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
