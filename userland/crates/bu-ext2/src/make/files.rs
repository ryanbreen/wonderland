//! Putting the files of a source on a filesystem that is laid out. Which inodes and
//! blocks they get is as in images that Debian 13's mke2fs made with -d.
use super::grow::Grown;
use super::source::{Item, Original, Source, What};
use super::*;
use std::collections::HashMap;

/// The most links that ext4 counts, and the size of a link that fits in an inode.
const LINKS: usize = 65000;
const SHORT: usize = 60;
pub(super) const ATTRIBUTES: usize = 0xea02_0000;
/// Behind the fields that an inode has, and a word that says what follows.
const START: usize = 128 + 32 + 4;
/// The number for the start of the name of the attribute that has the rest of a file that is
/// kept in its inode, and the end of that name.
const DATA: (u8, &[u8]) = (7, b"data");
/// The flag of such a file.
const INLINE_FLAG: usize = 0x1000_0000;

/// Where a part of a file goes: which file it is, the first byte of it, its place on the
/// disk, and how many bytes that is.
pub(super) struct Part {
    pub file: usize,
    pub from: usize,
    pub at: usize,
    pub len: usize,
}
/// Files whose contents are copied when the filesystem is written.
#[derive(Default)]
pub(super) struct Copied {
    pub from: Vec<Original>,
    pub parts: Vec<Part>,
    /// Whether attributes stay behind, as they do without the feature for them.
    pub plain: bool,
}

struct Block {
    at: usize,
    bytes: Vec<u8>,
    /// Where the last entry begins, and what it needs.
    last: usize,
    used: usize,
}
/// A directory that gets its entries.
struct Directory {
    number: usize,
    /// The directory above, and the entries behind that, where all of them are in the inode.
    short: Option<(usize, Block)>,
    blocks: Vec<Block>,
    map: Grown,
    folders: usize,
    /// The first block to look at for an entry of so many words. Room only gets less.
    first: [usize; 67],
}

impl Block {
    /// Enter a name behind the others, of which all have so much room.
    fn push(&mut self, room: usize, name: &[u8], number: usize, kind: u8) {
        let b = &mut self.bytes;
        if self.used > 0 {
            put(b, self.last + 4, self.used);
        }
        let at = self.last + self.used;
        put32(b, at, number);
        put(b, at + 4, (room - at).min(65535));
        b[at + 6] = name.len() as u8;
        b[at + 7] = kind;
        b[at + 8..at + 8 + name.len()].copy_from_slice(name);
        self.last = at;
        self.used = (8 + name.len()).next_multiple_of(4);
    }
}

fn refused(item: &Item, what: &str) -> Error {
    Error::other(format!("{}: {what}", item.path.display()))
}

impl Plan<'_> {
    /// Put the files of a folder on it. What is already there keeps its place.
    pub fn fill(&mut self, source: &Source) -> Result<()> {
        let mut next = self.first_inodes() + 1;
        let mut inodes: Vec<Inode> = Vec::new();
        let mut links = HashMap::new();
        self.copied.plain = source.plain || self.opt.compat & EXT_ATTR == 0;
        let mut root = self.reopen(ROOT)?;
        self.put(
            &source.items,
            &mut root,
            (&mut next, &mut inodes),
            &mut links,
        )?;
        self.close(root, None);
        for inode in inodes {
            self.keep_inode(inode.number, inode.bytes);
        }
        self.make_quotas()?;
        self.last_inode = next - 1;
        self.written = lifetime::kilobytes(self);
        Ok(())
    }

    /// Take back a directory that every filesystem starts with.
    fn reopen(&mut self, number: usize) -> Result<Directory> {
        let size = self.opt.size;
        let inode = self.inodes.iter().find(|inode| inode.number == number);
        let bytes = &inode.ok_or_else(bad)?.bytes;
        // The few blocks need no block for their map.
        if self.has_extents() && word(bytes, 46) != 0 {
            return Err(no_room("lost+found, which is in too many pieces"));
        }
        let count = long(bytes, 4) / size;
        let mut places = Vec::new();
        for i in 0..4 {
            if self.has_extents() && i < word(bytes, 42) {
                let entry = 52 + i * 12;
                let at = long(bytes, entry + 8);
                places.extend(at..at + word(bytes, entry + 4));
            }
        }
        if !self.has_extents() {
            places.extend((0..count).map(|i| long(bytes, 40 + i * 4)));
        }
        let goal = self.near(number);
        let mut map = Grown::new(self.has_extents(), size, goal);
        let mut blocks = Vec::new();
        for (i, &at) in places.iter().enumerate() {
            map.list(&mut self.space, i, at).ok_or_else(bad)?;
            let kept = self.contents.iter().position(|(place, _)| *place == at);
            let (_, bytes) = self.contents.swap_remove(kept.ok_or_else(bad)?);
            blocks.push(self.block(at, bytes));
        }
        Ok(Directory {
            number,
            short: None,
            blocks,
            map,
            folders: if number == ROOT { 1 } else { 0 },
            first: [0; 67],
        })
    }
    /// The bytes of a block of a directory that entries can have.
    fn entry_room(&self) -> usize {
        self.opt.size - if self.opt.sums() { 12 } else { 0 }
    }
    fn block(&self, at: usize, bytes: Vec<u8>) -> Block {
        let mut last = 0;
        while last + length(&bytes, last) < self.entry_room() {
            last += length(&bytes, last);
        }
        let used = match long(&bytes, last) {
            0 => 0,
            _ => (8 + usize::from(bytes[last + 6])).next_multiple_of(4),
        };
        Block {
            at,
            bytes,
            last,
            used,
        }
    }
    /// Give a directory another block, without entries.
    fn extend(&mut self, dir: &mut Directory) -> Result<()> {
        let logical = dir.blocks.len();
        let at = dir.map.take(&mut self.space, logical);
        let at = at.ok_or_else(|| no_room("directories"))?;
        let mut bytes = vec![0; self.opt.size];
        let room = self.entry_room();
        put(&mut bytes, 4, room.min(65535));
        if self.opt.sums() {
            put(&mut bytes, room + 4, 12);
            bytes[room + 7] = 0xde;
        }
        dir.blocks.push(Block {
            at,
            bytes,
            last: 0,
            used: 0,
        });
        Ok(())
    }
    /// Enter a name in the first block with room for it.
    fn enter(&mut self, dir: &mut Directory, name: &[u8], number: usize, kind: u8) -> Result<()> {
        let typed = self.opt.incompat & FILETYPE != 0;
        let kind = if typed { kind } else { 0 };
        let need = (8 + name.len()).next_multiple_of(4);
        if let Some((above, short)) = &mut dir.short {
            if short.bytes.len() - short.last - short.used >= need {
                short.push(short.bytes.len(), name, number, kind);
                return Ok(());
            }
            // What was in the inode goes to a block.
            let above = *above;
            let short = dir.short.take().map(|(_, short)| short.bytes);
            self.extend(dir)?;
            self.enter(dir, b".", dir.number, 2)?;
            self.enter(dir, b"..", above, 2)?;
            let entries = short.unwrap_or_default();
            let mut at = 0;
            while at < entries.len() && long(&entries, at) != 0 {
                let name = &entries[at + 8..][..usize::from(entries[at + 6])];
                self.enter(dir, name, long(&entries, at), entries[at + 7])?;
                at += word(&entries, at + 4);
            }
        }
        let room = self.entry_room();
        let mut i = dir.first[need / 4];
        while i < dir.blocks.len() && room - dir.blocks[i].last - dir.blocks[i].used < need {
            i += 1;
        }
        dir.first[need / 4] = i;
        if i == dir.blocks.len() {
            self.extend(dir)?;
        }
        dir.blocks[i].push(room, name, number, kind);
        Ok(())
    }
    /// The start of the groups that keep their tables together with that of an inode.
    fn near(&self, number: usize) -> usize {
        let group = (number - 1) / self.ipg;
        self.base(group - group % self.flex())
    }
    /// The first block of a file, after which its attributes go, or else that place.
    fn after(&self, number: usize, inode: &[u8]) -> usize {
        let extents = long(inode, 32) & EXTENTS_FLAG != 0;
        let first = match (extents, word(inode, 42), word(inode, 46)) {
            (false, _, _) => long(inode, 40),
            (_, 0, _) => 0,
            (_, _, 0) => long(inode, 60),
            _ => long(inode, 56),
        };
        if first == 0 {
            self.near(number)
        } else {
            first
        }
    }

    /// Keep the blocks of a directory that has all its entries, and what its inode says
    /// about them. An inode that is not kept yet is given.
    fn close(&mut self, dir: Directory, mut inode: Option<&mut Vec<u8>>) {
        let size = self.opt.size;
        if let (Some((above, short)), Some(inode)) = (&dir.short, inode.as_deref_mut()) {
            let above = (*above as u32).to_le_bytes();
            keep_inline(inode, &[&above[..], &short.bytes].concat());
            put(inode, 26, 2 + dir.folders);
            return;
        }
        let sums = self.opt.sums().then(|| self.seed(dir.number));
        let count = dir.blocks.len();
        for block in dir.blocks {
            let mut bytes = block.bytes;
            if let Some(seed) = sums {
                let sum = crc32c(seed, &bytes[..size - 12]);
                put32(&mut bytes, size - 4, sum as usize);
            }
            self.contents.push((block.at, bytes));
        }
        let blocks = dir.map.count();
        let (body, index) = dir.map.finish(sums);
        self.contents.extend(index);
        // A count that is too high for its field is written as one.
        let links = match 2 + dir.folders {
            n if n > LINKS => 1,
            n => n,
        };
        let known = inode.is_some();
        let mut own = Vec::new();
        let bytes = match inode {
            Some(bytes) => bytes,
            None => {
                let kept = self
                    .inodes
                    .iter()
                    .position(|kept| kept.number == dir.number);
                own = kept.map_or(own, |i| self.inodes.swap_remove(i).bytes);
                &mut own
            }
        };
        // A block of attributes is counted already.
        let held = if known { sectors(bytes) } else { 0 };
        put_sectors(bytes, held + blocks * (size / 512));
        put32(bytes, 4, count * size);
        put(bytes, 26, links);
        bytes[40..100].copy_from_slice(&body);
        if !known {
            self.keep_inode(dir.number, own);
        }
    }

    fn put(
        &mut self,
        items: &[Item],
        dir: &mut Directory,
        (next, inodes): (&mut usize, &mut Vec<Inode>),
        links: &mut HashMap<(u64, u64), (usize, u8)>,
    ) -> Result<()> {
        for item in items {
            if item.name.len() > 255 {
                return Err(refused(item, "the name is too long"));
            }
            if (dir.number, &item.name[..]) == (ROOT, b"lost+found") {
                let What::Folder(items) = &item.what else {
                    let text = "the new filesystem has a folder with this name";
                    return Err(refused(item, text));
                };
                let mut lost = self.reopen(LOST_FOUND)?;
                self.put(items, &mut lost, (&mut *next, &mut *inodes), links)?;
                self.close(lost, None);
                let kept = self
                    .inodes
                    .iter()
                    .position(|kept| kept.number == LOST_FOUND);
                let mut bytes = self.inodes.swap_remove(kept.ok_or_else(bad)?).bytes;
                let goal = self.after(LOST_FOUND, &bytes);
                self.describe(&mut bytes, item, goal)?;
                self.keep_inode(LOST_FOUND, bytes);
                continue;
            }
            // Another name of a file that is there.
            if let Some(&(number, kind)) = item.shared.and_then(|id| links.get(&id)) {
                // They have their numbers one after the other.
                let place = number - inodes[0].number;
                let bytes = &mut inodes[place].bytes;
                let count = word(bytes, 26) + 1;
                if count > LINKS {
                    return Err(refused(item, "too many links"));
                }
                put(bytes, 26, count);
                self.enter(dir, &item.name, number, kind)?;
                continue;
            }
            let number = *next;
            if number > self.ipg * self.groups {
                return Err(Error::other(format!(
                    "the filesystem has {} inodes, which are not enough for the files",
                    self.ipg * self.groups
                )));
            }
            *next += 1;
            let place = inodes.len();
            let empty = Map {
                blocks: Vec::new(),
                index: Vec::new(),
                body: [0; 60],
            };
            let (mode, kind) = match &item.what {
                What::File(_) => (0o100000, 1),
                What::Folder(_) => (0o040000, 2),
                What::Link(_) => (0o120000, 7),
                What::Node(mode, _) => match mode {
                    0o020000 => (*mode, 3),
                    0o060000 => (*mode, 4),
                    0o010000 => (*mode, 5),
                    _ => (0o140000, 6),
                },
            };
            let mut bytes = self.make_inode(mode, 1, 0, &empty);
            put32(&mut bytes, 32, 0);
            inodes.push(Inode {
                number,
                bytes: Vec::new(),
            });
            match &item.what {
                What::Folder(items) => {
                    self.set_map(&mut bytes, &[]);
                    let short = self.has_inline().then(|| {
                        let mut bytes = vec![0; SHORT - 4];
                        put(&mut bytes, 4, SHORT - 4);
                        let block = Block {
                            at: 0,
                            bytes,
                            last: 0,
                            used: 0,
                        };
                        (dir.number, block)
                    });
                    let mut new = Directory {
                        number,
                        short,
                        blocks: Vec::new(),
                        map: Grown::new(self.has_extents(), self.opt.size, self.near(number)),
                        folders: 0,
                        first: [0; 67],
                    };
                    self.enter(dir, &item.name, number, kind)?;
                    if new.short.is_none() {
                        self.extend(&mut new)?;
                        self.enter(&mut new, b".", number, 2)?;
                        self.enter(&mut new, b"..", dir.number, 2)?;
                    } else {
                        put32(&mut bytes, START - 4, ATTRIBUTES);
                    }
                    dir.folders += 1;
                    if dir.folders > LINKS - 2 && self.opt.restrict & DIR_NLINK == 0 {
                        return Err(refused(item, "too many folders in one"));
                    }
                    self.put(items, &mut new, (&mut *next, &mut *inodes), links)?;
                    if new.short.is_some() {
                        // The attribute of what is in the inode comes before the others.
                        self.close(new, Some(&mut bytes));
                        self.describe(&mut bytes, item, self.near(number))?;
                    } else {
                        self.describe(&mut bytes, item, new.blocks[0].at)?;
                        self.close(new, Some(&mut bytes));
                    }
                }
                What::File(len) if self.has_inline() && *len <= inline_room(&bytes) => {
                    self.enter(dir, &item.name, number, kind)?;
                    let from = Original {
                        path: item.path.clone(),
                        id: item.id,
                        len: *len,
                    };
                    let mut data = vec![0; *len];
                    let there = source::fill(&from.open()?, &mut data, 0)?;
                    data.truncate(there);
                    keep_inline(&mut bytes, &data);
                    self.describe(&mut bytes, item, self.near(number))?;
                }
                What::File(len) => {
                    self.enter(dir, &item.name, number, kind)?;
                    self.set_map(&mut bytes, &[]);
                    if self.has_inline() {
                        put32(&mut bytes, START - 4, ATTRIBUTES);
                    }
                    self.place(&mut bytes, number, item, *len)?;
                    let goal = self.after(number, &bytes);
                    self.describe(&mut bytes, item, goal)?;
                }
                What::Link(target) => {
                    self.enter(dir, &item.name, number, kind)?;
                    let mut goal = self.near(number);
                    if target.len() < SHORT {
                        bytes[40..40 + target.len()].copy_from_slice(target);
                    } else if self.has_inline() && target.len() <= inline_room(&bytes) {
                        keep_inline(&mut bytes, target);
                    } else {
                        let at = self.space.take_run(0, 1);
                        let at = at.ok_or_else(|| no_room("the files"))?.start;
                        let mut block = target.clone();
                        if block.len() >= self.opt.size {
                            return Err(refused(item, "the link is too long"));
                        }
                        block.resize(self.opt.size, 0);
                        self.contents.push((at, block));
                        self.set_map(&mut bytes, &[at]);
                        goal = at;
                    }
                    put32(&mut bytes, 4, target.len());
                    self.describe(&mut bytes, item, goal)?;
                }
                What::Node(_, (major, minor)) => {
                    let (major, minor) = (*major as usize, *minor as usize);
                    if major < 256 && minor < 256 {
                        put32(&mut bytes, 40, major << 8 | minor);
                    } else {
                        let new = minor & 255 | major << 8 | (minor & !255) << 12;
                        put32(&mut bytes, 44, new);
                    }
                    self.enter(dir, &item.name, number, kind)?;
                    // The original takes the number of a device for a block.
                    let goal = self.after(number, &bytes);
                    self.describe(&mut bytes, item, goal)?;
                }
            }
            inodes[place].bytes = bytes;
            if let Some(id) = item.shared {
                links.insert(id, (number, kind));
            }
        }
        Ok(())
    }

    /// The map of a file without blocks, or with one.
    fn set_map(&self, inode: &mut [u8], blocks: &[usize]) {
        let mut map = [0; 60];
        if self.has_extents() {
            for (i, value) in [0xf30a, blocks.len(), 4, 0].into_iter().enumerate() {
                put(&mut map, i * 2, value);
            }
            for &at in blocks {
                put(&mut map, 16, 1);
                put32(&mut map, 20, at);
            }
            put32(inode, 32, EXTENTS_FLAG);
        } else {
            for &at in blocks {
                put32(&mut map, 0, at);
            }
        }
        inode[40..100].copy_from_slice(&map);
        put_sectors(inode, self.held(blocks.len(), 0) * (self.opt.size / 512));
    }

    /// Give a file its blocks, and leave holes where it has only zeros.
    fn place(&mut self, inode: &mut [u8], number: usize, item: &Item, len: usize) -> Result<()> {
        let size = self.opt.size;
        if len == 0 {
            return Ok(());
        }
        let mut from = Original {
            path: item.path.clone(),
            id: item.id,
            len,
        };
        let runs = source::runs(&mut from, size)?;
        let len = from.len;
        put32(inode, 4, len);
        put32(inode, 108, len >> 32);
        let end = len.div_ceil(size);
        if end > Grown::most(self.has_extents(), size) {
            return Err(refused(item, "the file is too large for this filesystem"));
        }
        if len >> 31 > 0 && self.opt.restrict & LARGE_FILE == 0 {
            self.opt.restrict |= LARGE_FILE;
        }
        // With extents, a file takes the first blocks that are free.
        let goal = if self.has_extents() {
            0
        } else {
            self.near(number)
        };
        let mut map = Grown::new(self.has_extents(), size, goal);
        let file = self.copied.from.len();
        self.copied.from.push(from);
        for run in runs {
            // It can have grown since its length was read.
            for logical in run.start..run.end.min(end) {
                let at = map.take(&mut self.space, logical);
                let at = at.ok_or_else(|| no_room("the files"))? * size;
                let from = logical * size;
                let part = self.copied.parts.last_mut().filter(|part| {
                    part.file == file && part.from + part.len == from && part.at + part.len == at
                });
                match part {
                    Some(part) => part.len += size,
                    None => self.copied.parts.push(Part {
                        file,
                        from,
                        at,
                        len: size,
                    }),
                }
            }
        }
        let count = map.count();
        let (body, index) = map.finish(self.opt.sums().then(|| self.seed(number)));
        self.contents.extend(index);
        inode[40..100].copy_from_slice(&body);
        self.count(inode, item, count)
    }

    /// Add blocks to those that an inode counts.
    pub(super) fn count(&self, inode: &mut [u8], item: &Item, blocks: usize) -> Result<()> {
        let sum = sectors(inode) + blocks * (self.opt.size / 512);
        // The higher half counts only with the feature.
        if sum >> 32 > 0 && self.opt.restrict & HUGE_FILE == 0 {
            let text = "the file is too large for a filesystem without huge_file";
            return Err(refused(item, text));
        }
        put_sectors(inode, sum);
        Ok(())
    }

    /// Give an inode the owner, the permissions, the times, and the attributes that the
    /// file has in the source.
    fn describe(&mut self, inode: &mut [u8], item: &Item, goal: usize) -> Result<()> {
        let mode = word(inode, 0) & !0o7777 | item.permissions;
        put(inode, 0, mode);
        for (value, low, high) in [(item.owner.0, 2, 120), (item.owner.1, 24, 122)] {
            put(inode, low, value as usize & 0xffff);
            put(inode, high, value as usize >> 16);
        }
        let latest = self.opt.latest.map(|time| time as i64);
        for (time, [low, high]) in item.times.into_iter().zip([[8, 140], [16, 136], [12, 132]]) {
            let time = latest.map_or(time, |latest| latest.min(time));
            // The 32 bits have a sign, and two more count what is past the year 2038.
            let (least, most) = match inode.len() {
                128 => (i64::from(i32::MIN), i64::from(i32::MAX)),
                _ => (i64::from(i32::MIN), i64::from(i32::MIN) + (4 << 32) - 1),
            };
            let time = time.clamp(least, most);
            put32(inode, low, time as u32 as usize);
            if inode.len() > 128 {
                let epoch = (time - i64::from(time as i32)) >> 32;
                put32(inode, high, epoch as usize);
            }
        }
        self.attach(inode, item, goal)
    }

    /// Keep attributes: in the inode as long as there is room, and in a block after that.
    fn attach(&mut self, inode: &mut [u8], item: &Item, goal: usize) -> Result<()> {
        if self.copied.plain {
            return Ok(());
        }
        let (mut at, mut end) = (START, inode.len());
        if long(inode, 32) & INLINE_FLAG != 0 {
            end = START + word(inode, START + 2);
            at += (16 + DATA.1.len()).next_multiple_of(4);
        }
        let mut others = Vec::new();
        if inode.len() > START && !item.attributes.is_empty() {
            put32(inode, START - 4, ATTRIBUTES);
        }
        for attribute in &item.attributes {
            let (number, name, value) = attribute;
            let entry = (16 + name.len()).next_multiple_of(4);
            let room = value.len().next_multiple_of(4);
            // A word of zeros comes after the last entry.
            if at + entry + 4 + room > end {
                others.push(attribute);
                continue;
            }
            end -= room;
            entry_at(&mut inode[at..], *number, name, end - START, value.len());
            inode[end..end + value.len()].copy_from_slice(value);
            at += entry;
        }
        if others.is_empty() {
            return Ok(());
        }
        // The kernel looks for them in this order.
        others.sort_by_key(|(number, name, _)| (*number, name.len(), name));
        let size = self.opt.size;
        let mut block = vec![0; size];
        for (at, value) in [(0, ATTRIBUTES), (4, 1), (8, 1)] {
            put32(&mut block, at, value);
        }
        let (mut at, mut end) = (32, size);
        for (number, name, value) in others {
            let entry = (16 + name.len()).next_multiple_of(4);
            let room = value.len().next_multiple_of(4);
            if at + entry + 4 + room > end {
                return Err(refused(item, "too many extended attributes for one block"));
            }
            end -= room;
            entry_at(&mut block[at..], *number, name, end, value.len());
            put32(&mut block, at + 12, attribute_hash(name, value) as usize);
            block[end..end + value.len()].copy_from_slice(value);
            at += entry;
        }
        let place = self.space.take_run(goal, 1);
        let place = place.ok_or_else(|| no_room("the files"))?.start;
        if self.opt.sums() {
            let state = crc32c(self.opt.state(), &(place as u64).to_le_bytes());
            let sum = crc32c(state, &block);
            put32(&mut block, 16, sum as usize);
        }
        self.contents.push((place, block));
        put32(inode, 104, place);
        put(inode, 118, place >> 32);
        self.count(inode, item, self.opt.cluster)
    }
}

/// The length of an entry of a directory. 65536 does not fit, and is written as 65535.
fn length(block: &[u8], at: usize) -> usize {
    match word(block, at + 4) {
        65535 => 65536,
        len => len.max(8),
    }
}

/// How long a file can be that an inode of this size keeps: as many bytes as a map has, and
/// what an attribute has room for behind that.
fn inline_room(inode: &[u8]) -> usize {
    let entry = 16 + DATA.1.len() + 4;
    SHORT + (inode.len() - START - entry)
}
/// Keep a file in its inode.
fn keep_inline(inode: &mut [u8], data: &[u8]) {
    let (body, rest) = data.split_at(data.len().min(SHORT));
    inode[40..100].fill(0);
    inode[40..40 + body.len()].copy_from_slice(body);
    put32(inode, 32, INLINE_FLAG);
    put32(inode, 4, data.len());
    put32(inode, START - 4, ATTRIBUTES);
    let end = inode.len() - rest.len().next_multiple_of(4);
    entry_at(&mut inode[START..], DATA.0, DATA.1, end - START, rest.len());
    inode[end..end + rest.len()].copy_from_slice(rest);
}

/// The head of an attribute: the lengths of its name and its value, the number for the
/// start of the name, and where the value is.
fn entry_at(b: &mut [u8], number: u8, name: &[u8], value_at: usize, len: usize) {
    (b[0], b[1]) = (name.len() as u8, number);
    put(b, 2, value_at);
    put32(b, 8, len);
    b[16..16 + name.len()].copy_from_slice(name);
}
/// What a block keeps to tell a damaged attribute by: the bytes of the name, each after
/// a turn by five bits, and then the words of the value, each after one by sixteen.
fn attribute_hash(name: &[u8], value: &[u8]) -> u32 {
    let hash = name
        .iter()
        .fold(0u32, |hash, &b| hash.rotate_left(5) ^ u32::from(b));
    value.chunks(4).fold(hash, |hash, part| {
        let mut word = [0; 4];
        word[..part.len()].copy_from_slice(part);
        hash.rotate_left(16) ^ u32::from_le_bytes(word)
    })
}

#[test]
fn attributes_have_the_hashes_of_the_original() {
    // From blocks that Debian 13's debugfs wrote.
    for (name, value, hash) in [
        ("a", "", 0x61),
        ("ab", "", 0xc42),
        ("aaaaaaaa", "", 0x8421_0b51),
        ("zzzzzzzzzz", "", 0x7393_def4),
        ("a", "xy", 0x0061_7978),
        ("a", "12345678", 0x0a06_0267),
        ("zz", "1234567890ab", 0x6f5d_3a3f),
    ] {
        assert_eq!(
            attribute_hash(name.as_bytes(), value.as_bytes()),
            hash,
            "{name}"
        );
    }
}
