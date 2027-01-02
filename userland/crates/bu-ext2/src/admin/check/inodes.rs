//! The first pass: each inode by itself, the blocks that it uses, and its
//! attributes. From the kernel.org ext4 documentation.
use super::super::files::{
    attribute_block, attributes, has_extents, is_inline, length, mode, ATTRIBUTES,
};
use super::super::layout::*;
use super::super::*;
use super::inline::{add_rest, has_rest, APART, SMALL};
use super::maps::{Blocks, HOLLOW, KIND, ODD, USED};
use super::mend::{Last, Part};
use super::values::{entries, wrong};
use super::volume::{Folder, Page, Shared, Volume};
use super::{Halt, Problem};
use crate::crc::{crc32c, inode_sum};
use std::collections::BTreeSet;

const INDEX: usize = 0x1000;
pub(super) const EXTENT_MAP: usize = 0x8_0000;

fn reserved(n: usize, what: &str) -> String {
    format!("Reserved inode {n} (<{what}>) has invalid mode.")
}

/// The type of an inode, as directory entries give it.
pub fn kind(inode: &[u8]) -> u8 {
    match mode(inode) >> 12 {
        8 => 1,
        4 => 2,
        2 => 3,
        6 => 4,
        1 => 5,
        12 => 6,
        10 => 7,
        _ => 0,
    }
}
/// What the way through the blocks of one inode has found.
#[derive(Default)]
struct Walk {
    /// All blocks, with those that lead to others, and all of their clusters.
    count: usize,
    last: Last,
    /// The blocks of the file itself.
    held: usize,
    /// The place after the last block of the file.
    end: usize,
    /// The same, without room at the end that was never written.
    written: usize,
    /// The block that would go on from the last one.
    next: Option<usize>,
    scattered: bool,
    /// Something was damaged and stays so, so that the counts mean nothing.
    broken: bool,
    /// Something was damaged, and is left out from here on.
    mended: bool,
    /// Where the first hole of a directory ends, and where it begins.
    gap: Option<(usize, usize)>,
    /// Nothing of the list can be read, and the inode goes with it.
    gone: bool,
    /// Whether all blocks that there are none of are left out, once that is asked.
    answer: Option<bool>,
    /// How many blocks hold all of it, where that is known: the target of a symbolic
    /// link is one, and the value of an attribute has a checksum. And whether what
    /// follows it is left out.
    limit: Option<usize>,
    excess: Option<bool>,
    /// Leave out what is damaged without a word, and note what is there instead.
    quiet: bool,
    /// Every list that may be garbled is taken for damaged.
    strict: bool,
    /// How many blocks there are then, once that is asked.
    sound: Option<usize>,
    /// Lists that were found to be garbled, by how many steps they are above the data.
    /// Many places can lead to the same one.
    garbled: BTreeSet<(usize, usize)>,
    parts: Vec<Part>,
}
impl Walk {
    fn run(&mut self, block: usize, count: usize, held: usize) {
        self.scattered |= self.next.is_some_and(|next| next != block);
        self.next = Some(block + count);
        self.count += held;
    }
}
/// What is wrong with a list of attributes.
enum Flaw {
    Name,
    Size(usize),
    Room,
}
/// Check the entries that begin at `at`, whose values are counted from `base`.
/// With `values` one can name an inode that has its value.
fn flaw(data: &[u8], mut at: usize, base: usize, values: bool) -> Option<Flaw> {
    let mut places = Vec::new();
    loop {
        let Some(head) = data.get(at..at + 4) else {
            return Some(Flaw::Room);
        };
        if long(head, 0) == 0 {
            break;
        }
        let Some(entry) = data.get(at..at + 16) else {
            return Some(Flaw::Room);
        };
        // In a block of their own, each has a prefix.
        if base == 0 && entry[1] == 0 {
            return Some(Flaw::Name);
        }
        let next = at + (16 + usize::from(entry[0])).next_multiple_of(4);
        let apart = long(entry, 4) != 0;
        if next + 4 > data.len() || apart && !values {
            return Some(Flaw::Room);
        }
        if apart {
            at = next;
            continue;
        }
        let (start, size) = (base + word(entry, 2), long(entry, 8));
        if size > 0 {
            if size > data.len() || start + size > data.len() {
                return Some(Flaw::Size(size));
            }
            // The kernel fills each value up to four bytes.
            places.push((start, start + size.next_multiple_of(4)));
        }
        at = next;
    }
    places.sort_unstable();
    let mut free = at + 4;
    for (start, end) in places {
        if start < free || end > data.len() {
            return Some(Flaw::Room);
        }
        free = end;
    }
    None
}

/// Take the entries out of a list of attributes that cannot be true, and say
/// whether any are left.
fn sift(data: &mut [u8], at: usize, base: usize, values: bool) -> bool {
    let mut entries: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> = Vec::new();
    let (mut next, mut ended) = (at, false);
    while let Some(head) = data.get(next..next + 4) {
        if long(head, 0) == 0 {
            ended = true;
            break;
        }
        let Some(entry) = data.get(next..next + 16) else {
            break;
        };
        let end = next + (16 + usize::from(entry[0])).next_multiple_of(4);
        if end + 4 > data.len() {
            break;
        }
        let (start, size) = (base + word(entry, 2), long(entry, 8));
        let apart = long(entry, 4) != 0;
        // An attribute without a value, or with one elsewhere, lies nowhere.
        let value = if size == 0 || apart {
            0..0
        } else {
            start..start.saturating_add(size.next_multiple_of(4))
        };
        if (!apart || values) && value.end <= data.len() && (base > 0 || entry[1] != 0) {
            entries.push((next..end, value));
        }
        next = end;
    }
    let list = if ended { next + 4 } else { next };
    let mut kept: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> = Vec::new();
    for (entry, value) in entries {
        let apart = value.is_empty()
            || value.start >= list
                && kept
                    .iter()
                    .all(|(_, other)| other.end <= value.start || value.end <= other.start);
        if apart {
            kept.push((entry, value));
        }
    }
    let mut to = at;
    for (entry, _) in &kept {
        data.copy_within(entry.clone(), to);
        to += entry.len();
    }
    data[to..list].fill(0);
    // Without an end of its own the list has one now, unless a value lies there.
    ended |= to < next;
    ended && !kept.is_empty()
}

/// Whether this can be how a file is encrypted: the version, which gives the length, and how
/// the data and the names are encrypted. See "fscrypt_context" in the kernel.org documentation.
fn is_policy(policy: &[u8]) -> bool {
    matches!(
        (policy.first(), policy.len()),
        (Some(1), 28) | (Some(2), 40)
    ) && policy[1] != 0
        && policy[2] != 0
}
/// Set right the entries whose values lie where they should, but which name another place:
/// an inode on a volume that has no such inodes, or one behind the end without a value.
fn replace(data: &mut [u8], at: usize, base: usize, values: bool) -> bool {
    let mut some = false;
    for at in entries(data, at) {
        let entry = &data[at..at + 16];
        let (start, inode, size) = (word(entry, 2), long(entry, 4), long(entry, 8));
        if inode == 0 && size == 0 && start > data.len() - base {
            put(data, at + 2, 0);
        } else if inode != 0
            && !values
            && size > 0
            && size <= data.len()
            && base + start + size.next_multiple_of(4) <= data.len()
            && at + 16 + usize::from(data[at]) <= data.len()
            && wrong(data, at, base).is_none()
        {
            put32(data, at + 4, 0);
        } else {
            continue;
        }
        some = true;
    }
    some
}
/// Whether a block of entries begins with those that only the root has.
fn is_root(b: &[u8]) -> bool {
    let first = |at: usize, name: &[u8]| {
        long(b, at) == 2 && usize::from(b[at + 6]) == name.len() && b[at + 8..].starts_with(name)
    };
    first(0, b".") && word(b, 4) == 12 && first(12, b"..")
}

impl Volume<'_> {
    /// Go through all inodes that were ever used.
    pub fn inodes_pass(&mut self) -> Result<()> {
        /// How many blocks of inodes are read at once.
        const PIECE: usize = 32;
        self.own_blocks()?;
        let resize = self.resize_inode()?;
        if self.tally.hidden && !self.looks() {
            return Ok(());
        }
        self.pass(1)?;
        self.check_orphan_file()?;
        self.check_quota_files()?;
        self.claim_damaged();
        let bytes = self.disk.inode_bytes();
        let mut orphans = None;
        let mut table = Vec::new();
        for g in 0..self.count() {
            self.step(g, self.count())?;
            let group = self.group(g);
            if group.says(INODES_UNUSED) {
                continue;
            }
            let kept = self.disk.ipg.saturating_sub(group.unused);
            let used = if group.expected == Some(group.sum) {
                kept
            } else {
                self.disk.ipg
            };
            // Inodes in use that a descriptor with a wrong checksum hides.
            let hidden = match group.expected {
                Some(_) if group.flags & INODES_UNUSED != 0 => 0,
                Some(_) => kept,
                None => used,
            };
            let blocks = (used * bytes).div_ceil(self.disk.size);
            // The original looks at files with blocks of pointers or attributes
            // after the others of their group, in the order of those blocks.
            let mut later = Vec::new();
            for i in 0..used {
                // A few blocks at a time stay in the cache of the processor.
                let at = i % (PIECE * self.disk.size / bytes) * bytes;
                if at == 0 {
                    let first = i * bytes / self.disk.size;
                    let count = PIECE.min(blocks - first);
                    self.run_into(group.table + first, count, &mut table)?;
                }
                let inode = &table[at..at + bytes];
                let n = g * self.disk.ipg + i + 1;
                if inode.iter().all(|&b| b == 0) && n != 2 {
                    continue;
                }
                let mut inode = inode.to_vec();
                if !self.fields(n, &mut inode, &mut orphans)? {
                    continue;
                }
                self.tally.errors |= i >= hidden;
                let pointers = (12..15).map(|i| long(&inode, 40 + i * 4)).find(|&b| b != 0);
                let key = pointers.unwrap_or(attribute_block(&inode));
                if n != 7 && key != 0 && !has_extents(&inode) && matches!(kind(&inode), 1 | 2 | 7) {
                    later.push((key, n, inode));
                } else {
                    self.content(n, inode, resize)?;
                }
            }
            later.sort_unstable_by_key(|&(key, n, _)| (key, n));
            for (_, n, inode) in later {
                self.content(n, inode, resize)?;
            }
        }
        self.step(self.count(), self.count())?;
        self.folders.sort_unstable_by_key(|folder| folder.node);
        self.shared_attributes()?;
        self.settle_values()?;
        self.settle_blocks()?;
        if self.nodes.state(2) & KIND != 2 && !self.looks() && !self.tally.hidden {
            self.make_root()?;
        }
        if self.remake_room && !self.tally.hidden {
            self.make_room_inode()?;
        }
        Ok(())
    }
    /// The blocks that the volume needs for itself.
    fn own_blocks(&mut self) -> Result<()> {
        let disk = &self.disk;
        let mut each = (disk.ratio > 1).then(|| Blocks::new(disk.first, disk.per, disk.count, 1));
        for g in 0..self.count() {
            let group = self.group(g);
            let table = self.disk.table;
            for (what, at, count, room) in [
                ("Block bitmap", group.block_map, 1, true),
                ("Inode bitmap", group.inode_map, 1, true),
                ("Inode table", group.table, table, false),
            ] {
                if !self.disk.places(g, at, count) {
                    let mut text = format!("{what} for group {g} is not in group.  (block {at})");
                    if !room {
                        text += "\nWARNING: SEVERE DATA LOSS POSSIBLE.";
                    }
                    self.hide(Problem::new(text).line().relocate())?;
                    return Err(Error::other(Halt::Stopped));
                }
            }
            let copies = self.disk.copies(g);
            let (first, count) = copies.descriptors.unwrap_or_default();
            let span = self.disk.span(g);
            let mut twice = None;
            // What the filesystem needs can share its clusters.
            let mut claim = |v: &mut Self, at, count| {
                let mut note = |run: std::ops::Range<usize>| {
                    twice.get_or_insert(run.start);
                };
                match &mut each {
                    None => v.blocks.claim(at, count, note),
                    Some(each) => {
                        each.claim(at, count, &mut note);
                        v.blocks.claim(at, count, |_| {});
                    }
                }
                v.fixed.claim(at, count, |_| {});
            };
            for (at, count) in [
                (
                    copies.superblock.unwrap_or(span.start),
                    copies.superblock.iter().len(),
                ),
                (first.max(span.start), count),
                (group.block_map, 1),
                (group.inode_map, 1),
                (group.table, table),
            ] {
                if at + count > self.disk.blocks {
                    return Err(CORRUPT.into());
                }
                claim(self, at, count);
            }
            let sign = self.disk.protected();
            if let Some(at) = sign.filter(|at| span.contains(at)) {
                claim(self, at, 1);
            }
            // The room for more groups is no file's either.
            let room = first + count..(first + count + copies.reserved).min(span.end);
            if count > 0 && !room.is_empty() {
                self.fixed.claim(room.start, room.len(), |_| {});
                if self.disk.ratio > 1 {
                    // The inode that leads to them does not have their clusters.
                    self.blocks.claim(room.start, room.len(), |_| {});
                }
            }
            if let Some(b) = twice {
                let text = format!(
                    "Group {g}'s bitmaps or inodes lie at block {b}, which the filesystem needs for something else."
                );
                self.hide(Problem::new(text).line().relocate())?;
            }
        }
        self.exact = each;
        Ok(())
    }
    /// Whether the inode that holds the room for the group table to grow is as it
    /// should be: one block of pointers to the first of them, which in turn point
    /// to their copies.
    fn resize_inode(&mut self) -> Result<bool> {
        if self.inodes() < 7 {
            return Ok(true);
        }
        let inode = self.inode(7)?;
        if self.disk.compat() & RESIZE == 0 {
            if inode[40..100].iter().any(|&b| b != 0) || long(&inode, 28) != 0 {
                let text = "Resize_inode not enabled, but the resize inode is non-zero.";
                if self.must(Problem::new(text).clear())? {
                    self.edit_inode(7, |inode| inode.fill(0))?;
                }
            }
            return Ok(true);
        }
        let reserved = word(&self.disk.sb, 206);
        let places = self.places_of_room();
        let copies = self.copies_of_room();
        let Some(&first) = places.first() else {
            // Each meta group keeps its own table, which cannot grow.
            let problem = Problem::new("Resize inode not valid.").recreate();
            self.hide(problem)?;
            return Ok(false);
        };
        let per = self.disk.size / 4;
        let double = long(&inode, 40 + 13 * 4);
        // It has pointers, not extents, and nothing that is kept in the inode.
        let sound = mode(&inode) >> 12 == 8
            && word(&inode, 26) != 0
            && long(&inode, 32) & 0x1008_0000 == 0
            && (0..15).all(|i| i == 13 || long(&inode, 40 + i * 4) == 0)
            && (self.disk.first..self.disk.blocks).contains(&double);
        let sound = sound && {
            let table = self.block(double)?;
            let mut sound = true;
            for (i, pointer) in table.chunks_exact(4).enumerate() {
                let pointer = long(pointer, 0);
                let place =
                    (first..first + reserved).find(|b| (b - 1024 / self.disk.size - 1) % per == i);
                sound &= pointer == place.unwrap_or(0);
                if let Some(at) = place.filter(|_| sound) {
                    let list = self.block(at)?;
                    sound &= list.chunks_exact(4).enumerate().all(|(k, b)| {
                        long(b, 0) == copies.get(k).map_or(0, |further| at + further)
                    });
                }
            }
            sound
        };
        if !sound {
            let problem = Problem::new("Resize inode not valid.").recreate().stop();
            if self.must(problem)? || self.looks() {
                self.edit_inode(7, |inode| inode.fill(0))?;
                for first in places {
                    // It has none until it is made again.
                    let end = (first + reserved).min(self.disk.blocks);
                    self.blocks.claim(first, end - first, |_| {});
                }
                self.remake_room = true;
                return Ok(true);
            }
        }
        Ok(sound)
    }

    /// A small number for the time of deletion chains files that lost their last
    /// name. The answer says whether to take it away.
    fn was_orphan(&mut self, n: usize, orphans: &mut Option<bool>) -> Result<bool> {
        let fix = match *orphans {
            Some(fix) => fix,
            None => {
                let text = "Inodes that were part of a corrupted orphan linked list found.";
                let fix = self.ask(Problem::new(text).stop())?;
                *orphans.insert(fix)
            }
        };
        let text = format!("Inode {n} was part of the orphaned inode list.");
        self.settled(&text, fix)?;
        Ok(fix)
    }
    /// Check what an inode says about itself. The answer says whether something
    /// links to it, so that its blocks count.
    fn fields(
        &mut self,
        n: usize,
        inode: &mut Vec<u8>,
        orphans: &mut Option<bool>,
    ) -> Result<bool> {
        let first = self.first_inode();
        if n == 1 {
            return self.bad_blocks(inode);
        }
        if n == 7 && self.remake_room {
            return Ok(false);
        }
        if n == 2 && (mode(inode) >> 12 != 4 || word(inode, 26) == 0) {
            return self.no_root(inode);
        }
        if n < first && n != 2 && !(n == 7 && self.disk.compat() & RESIZE != 0) {
            // The kernel can put a file for a boot loader there, which no name leads to.
            let loader = n == 5 && mode(inode) >> 12 == 8;
            let has_data = inode[28..32].iter().chain(&inode[40..112]).any(|&b| b != 0);
            let counts = matches!(n, 3 | 4) && self.quota_file(n - 3).is_some();
            if counts && kind(inode) != 1 {
                let text = "Quota inode is not a regular file.";
                if self.ask(Problem::new(text).clear())? {
                    // It is made again after the last pass.
                    inode.fill(0);
                    self.stage_inode(n, inode.clone())?;
                }
                return Ok(false);
            }
            let expected = loader && has_data || counts || long(&self.disk.sb, 0xe0) == n;
            // Measured: garbage without data counts too, but each number has its own rule.
            let odd = match n {
                3 | 4 | 8 => word(inode, 26) != 0,
                5 => kind(inode) == 2,
                _ => mode(inode) != 0,
            };
            if !expected && has_data && n > 10 {
                // The count of reserved inodes may be what is wrong, and this a file.
                return Err(Error::other(format!(
                    "inode {n} has blocks, but the superblock says that it is reserved; the check ends here"
                )));
            }
            if !expected && (has_data || odd) && n != 7 {
                let text = match n {
                    3 | 4 => "Quota inode is not in use, but contains data.".into(),
                    5 => reserved(n, "The boot loader inode"),
                    6 => reserved(n, "The undelete directory inode"),
                    8 => "Journal inode is not in use, but contains data.".into(),
                    _ => reserved(n, &format!("Reserved inode {n}")),
                };
                // Without a checksum or a directory that says so, nothing shows that the
                // inodes of the group lie here, and this can be one of a file.
                let is_file = kind(inode) != 0 && word(inode, 26) != 0;
                if is_file && self.group(0).expected.is_none() && self.directories(0)?.0 == 0 {
                    self.give_up(Problem::new(text).clear().stop())?;
                    return Ok(true);
                }
                if self.ask(Problem::new(text).clear())? {
                    inode.fill(0);
                    self.stage_inode(n, inode.clone())?;
                    return Ok(false);
                }
                // Its blocks stay its own.
                return Ok(true);
            }
            if !expected {
                // One that nobody has written yet has no checksum.
                if inode.iter().all(|&b| b == 0) {
                    return Ok(false);
                }
                let before = inode.clone();
                let flags = self.stray_flags(n, inode)?;
                if flags & INLINE != 0 && flags & EXTENT_MAP != 0 {
                    let text =
                        format!("Inode {n} seems to have inline data but extent flag is set.");
                    if self.ask(Problem::new(text).line())? {
                        put32(inode, 32, flags & !(INLINE | EXTENT_MAP));
                    }
                }
                if *inode == before {
                    self.checksum(n, inode)?;
                } else {
                    self.stage_inode(n, inode.clone())?;
                }
                return Ok(false);
            }
        }
        // Where only the count of links is wrong, that is set right with the others.
        if n >= first && !self.is_live(n, inode)? {
            let deleted = long(inode, 20);
            let odd = match deleted {
                0 => mode(inode) != 0,
                _ => self.chains(deleted),
            };
            if odd {
                let fix = if deleted == 0 {
                    let text = format!("Deleted inode {n} has zero dtime.");
                    self.ask(Problem::new(text))?
                } else {
                    self.was_orphan(n, orphans)?
                };
                if fix {
                    put32(inode, 20, self.time);
                    self.stage_inode(n, inode.clone())?;
                    return Ok(false);
                }
            }
            self.checksum(n, inode)?;
            return Ok(false);
        }
        let deleted = long(inode, 20);
        if deleted != 0 {
            let mut done = self.chains(deleted) && self.was_orphan(n, orphans)?;
            if !done && n == 2 {
                let text = "Root inode has dtime set (probably due to old mke2fs).";
                done = self.ask(Problem::new(text))?;
            }
            if !done && (n == 2 || n >= first && !self.is_kept(n)) {
                let text = format!("Inode {n} is in use, but has dtime set.");
                done = self.ask(Problem::new(text))?;
            }
            if done {
                put32(inode, 20, 0);
                self.stage_inode(n, inode.clone())?;
                *inode = self.inode(n)?;
            }
        }
        if inode.len() > 128 {
            let extra = word(inode, 128);
            if extra != 0 && (extra < 4 || extra % 4 != 0 || extra > inode.len() - 128) {
                let text = format!("Inode {n} has a extra size ({extra}) which is invalid");
                if self.ask(Problem::new(text).line())? {
                    // As much as the volume wants in new inodes.
                    let want = word(&self.disk.sb, 0x15e);
                    let usual = if want == 0 { 32 } else { want };
                    let room = inode.len() - 128;
                    put(inode, 128, usual.min(room));
                    self.stage_inode(n, inode.clone())?;
                    *inode = self.inode(n)?;
                }
            }
        }
        Ok(true)
    }
    /// Repair the inode of the root, which is no directory in use, if its blocks are
    /// those of the root. The answer is that of `fields`.
    fn no_root(&mut self, inode: &mut Vec<u8>) -> Result<bool> {
        let problem = Problem::new("Root inode is not a directory.");
        if self.looks() {
            self.hide(problem.clear())?;
            return Ok(word(inode, 26) != 0);
        }
        if !self.is_table_of_first()? {
            // It is the first sign that the inodes of its group lie elsewhere.
            self.give_up(problem.clear().stop())?;
            return Ok(false);
        }
        let bare = inode.iter().all(|&b| b == 0);
        if bare {
            // It gets another one below.
            return Ok(false);
        }
        let was = mode(inode);
        put(inode, 0, 0o40000 | was & 0o7777);
        let first = self
            .lead(2, inode)?
            .into_iter()
            .find(|p| p.first == Some(0));
        let whole = match first {
            Some(first) => is_root(&self.block(first.block)?),
            None => false,
        };
        if !whole {
            if self.must(problem.clear().stop())? {
                inode.fill(0);
                self.stage_inode(2, inode.clone())?;
            }
            return Ok(false);
        }
        if was == 0 {
            put(inode, 0, 0o40755);
        }
        let links = word(inode, 26).max(2);
        put(inode, 26, links);
        put32(inode, 20, 0);
        if !self.must(problem.stop())? {
            return Ok(false);
        }
        self.stage_inode(2, inode.clone())?;
        *inode = self.inode(2)?;
        Ok(true)
    }
    /// Whether the inodes of the first group are where they should be: most of them
    /// look like some.
    pub fn is_table_of_first(&mut self) -> Result<bool> {
        let table = self.run(self.group(0).table, self.disk.table)?;
        let inodes = table.chunks_exact(self.disk.inode_bytes());
        let (mut good, mut bad) = (0, 0);
        for (i, inode) in inodes.take(self.disk.ipg).enumerate().skip(10) {
            if inode.iter().all(|&b| b == 0) {
                continue;
            }
            let sound = if self.disk.has_sums() {
                inode_sum(self.disk.seed, i + 1, inode) == stored_sum(inode)
            } else {
                kind(inode) != 0
            };
            good += usize::from(sound);
            bad += usize::from(!sound);
        }
        Ok(good > bad)
    }
    /// Make a root where there is none. Its first block may still be there, in use
    /// and nobody's.
    fn make_root(&mut self) -> Result<()> {
        let text = "Root inode not allocated.";
        let problem = Problem::new(text).verb("Allocate", "ALLOCATED");
        if !self.must(problem.stop())? {
            return Ok(());
        }
        let mut left = 1 << 16;
        let mut found = None;
        'groups: for g in 0..self.count() {
            let group = self.group(g);
            let Ok(map) = self.disk.block_map(self.f, g, &group) else {
                continue;
            };
            let (span, ratio) = (self.disk.span(g), self.disk.ratio);
            for at in span.clone().filter(|b| bit(&map, (b - span.start) / ratio)) {
                if self.blocks.has(at) || left == 0 {
                    continue;
                }
                left -= 1;
                if is_root(&self.block(at)?) {
                    found = Some(at);
                    break 'groups;
                }
            }
        }
        let at = match found {
            Some(at) => at,
            None => self.fresh(1)?.start,
        };
        let inode = self.new_folder(at, 0o755);
        if found.is_none() {
            self.empty_folder(2, at, 2, &inode)?;
        }
        self.redo = true;
        self.stage_inode(2, inode)
    }
    /// Whether an inode says that it is no file, or that it was deleted. A small
    /// number in the place of that time is the next one in the chain of orphans,
    /// and some of those are files that were being cut short.
    pub fn is_gone(&self, inode: &[u8]) -> bool {
        word(inode, 26) == 0 && (mode(inode) == 0 || long(inode, 20) > self.inodes())
    }
    /// Whether an inode is a file. One without links is, unless it has a time of
    /// deletion, when a directory names it, or one that cannot be read might. What
    /// its bitmap says does not count: a file kept by mistake can be deleted again,
    /// and one deleted by mistake is gone.
    pub fn is_live(&mut self, n: usize, inode: &[u8]) -> Result<bool> {
        if self.is_gone(inode) {
            return Ok(false);
        }
        if word(inode, 26) != 0 {
            return Ok(true);
        }
        let deleted = long(inode, 20);
        let unsure = deleted == 0 || self.chains(deleted);
        let named = self.names()?;
        Ok(named[n] != 0 || named[0] != 0 && unsure)
    }
    /// Whether a time of deletion can only be the next number in the chain of orphans.
    /// Where the volume has more inodes than its own times have seconds, it is a time.
    fn chains(&self, deleted: usize) -> bool {
        let times = [0x2c, 0x30, 0x108].map(|at| long(&self.disk.sb, at));
        let old = |&time: &usize| time == 0 || time >= self.inodes();
        deleted < self.inodes() && times.iter().all(old)
    }
    /// The first inode holds the blocks that are damaged on the device.
    fn bad_blocks(&mut self, inode: &[u8]) -> Result<bool> {
        if self.listed.is_some() {
            // Another list takes its place.
            return Ok(false);
        }
        let sum = self.disk.has_sums() && inode_sum(self.disk.seed, 1, inode) != stored_sum(inode);
        let sum = sum
            && (0..12).all(|i| {
                let b = long(inode, 40 + i * 4);
                b == 0 || self.exists(b, 1)
            });
        if sum
            || mode(inode) != 0
            || long(inode, 32) != 0
            || [2, 24, 26].iter().any(|&at| word(inode, at) != 0)
            || long(inode, 104) != 0
            || has_extents(inode)
        {
            let problem = Problem::new("The bad block inode looks invalid.");
            if self.must(problem.clear().stop())? {
                self.edit_inode(1, |inode| inode.fill(0))?;
            }
            return Ok(false);
        }
        let mut inode = inode.to_vec();
        let wrong: Vec<_> = (0..12)
            .map(|i| (i, long(&inode, 40 + i * 4)))
            .filter(|&(_, b)| b != 0 && !self.exists(b, 1))
            .collect();
        if !wrong.is_empty() {
            let text = "Bad block inode has illegal block(s).";
            let clear = self.must(Problem::new(text).clear().stop())?;
            for (i, b) in wrong {
                let text = format!("Illegal block #{i} ({b}) in bad block inode.");
                self.cleared(&text, clear)?;
                put32(&mut inode, 40 + i * 4, 0);
            }
            if clear {
                self.stage_inode(1, inode.clone())?;
            }
        }
        let Ok(runs) = self.disk.map(self.f, 1, &inode) else {
            let text = "Bad block inode has illegal block(s).";
            if self.must(Problem::new(text).clear().stop())? {
                self.edit_inode(1, |inode| inode.fill(0))?;
            }
            return Ok(false);
        };
        for run in runs {
            let needed = self.exact.as_ref().unwrap_or(&self.blocks);
            let twice = needed.within(run.block..run.block + run.count);
            self.blocks.claim(run.block, run.count, |_| {});
            if matches!(run.place, super::super::files::Use::Data(_)) {
                self.census.bad += run.count;
            }
            let mut twice = twice.into_iter().flatten();
            if let Some(b) = twice.find(|&b| !self.is_spare_copy(b)) {
                let text = format!("Block {b} is damaged, and the filesystem needs it.");
                self.hide(Problem::new(text).line().relocate())?;
            }
        }
        Ok(false)
    }
    /// Whether a block holds a copy of the superblock or of the descriptors, which the
    /// volume can go without.
    fn is_spare_copy(&self, block: usize) -> bool {
        let g = (block - self.disk.first) / self.disk.per;
        let copies = self.disk.copies(g);
        let has = |(first, count)| (first..first + count + copies.reserved).contains(&block);
        g > 0 && (copies.superblock == Some(block) || copies.descriptors.is_some_and(has))
    }
    /// Give an inode a new checksum when nothing else was wrong with it.
    fn checksum(&mut self, n: usize, inode: &[u8]) -> Result<()> {
        if !self.disk.has_sums() || inode_sum(self.disk.seed, n, inode) == stored_sum(inode) {
            return Ok(());
        }
        let text = format!("Inode {n} passes checks, but checksum does not match inode.");
        if self.ask(Problem::new(text))? {
            self.stage_inode(n, inode.to_vec())?;
        }
        Ok(())
    }
    /// Check what belongs to an inode: its blocks, how many there are, its size,
    /// and its attributes.
    fn content(&mut self, n: usize, mut inode: Vec<u8>, resize: bool) -> Result<()> {
        // Every file comes here, so this memory is used again.
        let mut before = std::mem::take(&mut self.before);
        before.clone_from(&inode);
        if n >= self.first_inode() && !self.is_kept(n) && !self.looks() {
            // The names can still say that it is a pipe or a device.
            let special = matches!(kind(&inode), 3..=6);
            let junk = self.is_junk(&inode) && !(special && self.confirmed(n, kind(&inode))?);
            let mut gone =
                junk.then(|| format!("Inode {n} is in use, but holds nothing that can be true."));
            if gone.is_none() && self.is_doubtful(n, &inode)? {
                match self.better_type(n, &inode)? {
                    Some(right) => {
                        if !self.retype(n, &mut inode, right)? {
                            return Ok(());
                        }
                    }
                    None if kind(&inode) == 0 => {
                        gone = Some(format!("Inode {n} has invalid mode (0{:o}).", mode(&inode)));
                    }
                    None => {}
                }
            }
            if let Some(text) = gone {
                self.nodes.set(n, USED | ODD);
                if self.must(Problem::new(text).line().clear_inode().stop())? {
                    self.nodes.set(n, 0);
                    self.redo = true;
                    inode.fill(0);
                    self.stage_inode(n, inode)?;
                }
                return Ok(());
            }
        }
        let mut state = USED | kind(&inode);
        let (kind, mut flags) = (kind(&inode), long(&inode, 32));
        self.nodes.set(n, state);
        self.nodes.say(n, word(&inode, 26));
        if self.unmarked(&inode) {
            let text = format!("Inode {n} missing EXTENT_FL, but is in extents format");
            if self.ask(Problem::new(text).line())? {
                flags |= EXTENT_MAP;
                put32(&mut inode, 32, flags);
            }
        }
        if self.is_kept(n) {
            self.nodes.link(n);
        }
        self.check_inline(n, &mut inode)?;
        flags = self.stray_flags(n, &mut inode)?;
        if flags & ENCRYPTED != 0 && self.policy_of(&inode)?.is_some_and(|p| !is_policy(&p)) {
            // Not even with its key can it be read.
            let text = format!("Encrypted inode {n} has corrupt encryption extended attribute.");
            if self.must(Problem::new(text).line().clear_inode().stop())? {
                self.nodes.set(n, 0);
                self.redo = true;
                inode.fill(0);
                return self.stage_inode(n, inode);
            }
        }
        // Data in the inode has no blocks, and would be lost with the flag.
        let inline = flags & INLINE != 0
            && !has_extents(&inode)
            && word(&inode, 40) != 0xf30a
            && self.is_bare(&inode)
            && long(&inode, 4) <= inode.len();
        let foreign = flags
            & self.foreign()
            & !if inline || has_rest(&inode) {
                INLINE
            } else {
                0
            };
        if foreign != 0 {
            let text = format!(
                "Inode {n} has flags (0x{foreign:x}) of features that this filesystem does not have."
            );
            if self.ask(Problem::new(text).line().clear().stop())? || self.looks() {
                flags &= !foreign;
                put32(&mut inode, 32, flags);
            }
        }
        if flags & self.foreign() != 0 {
            let text = format!(
                "Inode {n} has flags (0x{flags:x}) of features that this filesystem does not have."
            );
            self.hide(Problem::new(text).line().clear())?;
            return Ok(());
        }
        if flags & 0x2000 != 0 {
            let text = format!("Inode {n} has imagic flag set.");
            if self.ask(Problem::new(text).clear().stop())? {
                flags &= !0x2000;
                put32(&mut inode, 32, flags);
            }
        }
        if flags & 0x30 != 0 && matches!(kind, 3..=7) {
            let text = format!(
                "Special (device/socket/fifo/symlink) file (inode {n}) has immutable\nor append-only flag set."
            );
            if self.ask(Problem::new(text).clear().ignored().small())? {
                put32(&mut inode, 32, flags & !0x30);
            }
        }
        if kind == 0 {
            // Its blocks cannot be told from anything else.
            self.nodes.set(n, state | ODD);
            if self.looks() {
                return self.said_blocks(n, &mut inode, 0);
            }
            let text = format!("Inode {n} has invalid mode (0{:o}).", mode(&inode));
            return self.hide(Problem::new(text).line().clear().stop());
        }
        let inner = self.inner_attributes(n, &mut inode)?;
        let own = inner + self.attribute_block(n, &mut inode, &mut state)?;
        let inline = is_inline(&inode);
        if inline {
            self.inline_size(n, &mut inode)?;
        }
        let link = kind == 7 && self.disk.fast_link(&inode).is_some();
        let short = kind == 7 && !has_extents(&inode) && self.disk.held(&inode) == own;
        let mut walk = Walk {
            limit: if link || short || inline {
                None
            } else {
                self.limit(n, &inode)?
            },
            ..Walk::default()
        };
        if inline && kind == 2 {
            self.pages.push(Page {
                node: n,
                index: 0,
                block: APART + n,
                count: 1,
            });
        }
        if matches!(kind, 1 | 2 | 7) && !link && !short && !inline {
            if has_extents(&inode) {
                if self.disk.incompat() & EXTENTS == 0 {
                    let text = format!(
                        "Inode {n} is in extent format, but superblock is missing EXTENTS feature"
                    );
                    self.hide(Problem::new(text).line())?;
                    return Ok(());
                }
                self.extent_blocks(n, &inode, &mut walk)?;
            } else {
                self.pointer_blocks(n, &inode, &mut walk)?;
            }
        }
        if kind == 2 && walk.gap.is_some() && !walk.broken && !self.looks() {
            // A file with a hole is none, whatever its mode says.
            if let Some(right) = self.better_type(n, &inode)? {
                if self.retype(n, &mut inode, right)? {
                    self.redo = true;
                    self.stage_inode(n, inode)?;
                }
                return Ok(());
            }
        }
        if kind == 2 && walk.held == 0 && !walk.gone && !walk.broken && !inline {
            let text = format!("Inode {n} is a zero-length directory.");
            walk.gone = self.must(Problem::new(text).clear().stop())?;
            walk.broken = !walk.gone;
        } else if let Some((at, to)) = walk.gap.filter(|_| kind == 2 && !walk.broken) {
            // The order of its blocks does not matter, but for the first.
            let text = format!("Directory inode {n} block {at} should be at block {to}.");
            if self.agree(&mut walk, || Problem::new(text))? {
                walk.end = walk.held;
            }
        }
        if walk.gone {
            // What it shared with others is counted again.
            self.redo = true;
            self.nodes.set(n, 0);
            if n == 2 {
                inode.fill(0);
                return self.stage_inode(n, inode);
            }
            put(&mut inode, 26, 0);
            put32(&mut inode, 20, self.time);
            return self.stage_inode(n, inode);
        }
        if walk.mended && !walk.broken {
            self.mend.push(n);
        }
        if self.disk.ratio > 1 && walk.count > 0 && !has_extents(&inode) && !matches!(n, 1 | 7) {
            let text = format!("Inode {n} on bigalloc filesystem cannot be block mapped.");
            if self.ask(Problem::new(text).stop())? && !walk.broken {
                self.mapped.push(n);
            }
        }
        // One as long as a group has to be in pieces.
        walk.scattered &= walk.count < self.disk.per;
        if walk.scattered && n != 7 {
            self.fragmented += 1;
        }
        self.take_census(n, &inode, walk.scattered);
        match kind {
            2 => {
                self.folders.push(Folder {
                    node: n,
                    above: 0,
                    parent: if n == 2 { 2 } else { 0 },
                });
            }
            7 => {
                if !self.is_link(&inode, link)? {
                    state |= ODD;
                }
            }
            3..=6 if flags & EXTENT_MAP != 0 => state |= ODD,
            _ => {}
        }
        self.sizes(n, &mut inode, kind, &walk, own, resize)?;
        self.large |= kind == 1 && length(&inode) >> 31 != 0;
        if self.strays(&inode).iter().any(|stray| stray.is_some()) {
            state |= ODD;
        }
        if flags & INDEX != 0 {
            self.index_flag(n, &mut inode, kind)?;
        }
        if kind == 1 && length(&inode) == 0 && walk.count == 0 && attribute_block(&inode) == 0 {
            let bare = inode.len() == 128 || {
                let at = 128 + word(&inode, 128);
                inode.get(at..at + 4).is_none_or(|m| long(m, 0) == 0)
            };
            if bare {
                state |= HOLLOW;
            }
        }
        self.nodes.set(n, state);
        let same = inode == before;
        self.before = before;
        if same {
            self.checksum(n, &inode)
        } else {
            self.stage_inode(n, inode)
        }
    }
    fn take_census(&mut self, n: usize, inode: &[u8], scattered: bool) {
        let kind = usize::from(kind(inode));
        let own = n == 2 || n >= self.first_inode();
        let listed = !self.is_kept(n);
        let fast = self.disk.fast_link(inode).is_some();
        let census = &mut self.census;
        // The inode that has the room for more groups can be one.
        census.large += usize::from(kind == 1 && length(inode) >> 31 != 0);
        if has_extents(inode) {
            let depth = word(inode, 46);
            census.depths.resize(census.depths.len().max(depth + 1), 0);
            census.depths[depth] += 1;
        }
        if !own || !listed {
            return;
        }
        census.kinds[kind] += 1;
        census.fast += usize::from(kind == 7 && fast);
        census.scattered += usize::from(kind == 2 && scattered);
        if matches!(kind, 1 | 2 | 7) && !fast && !has_extents(inode) && !is_inline(inode) {
            for (i, count) in census.pointers.iter_mut().enumerate() {
                *count += usize::from(long(inode, 88 + i * 4) != 0);
            }
        }
    }
    /// Clear flags of features that the volume does not have, where the rest of
    /// the inode is as it would be without them. The answer is the flags left.
    fn stray_flags(&mut self, n: usize, inode: &mut [u8]) -> Result<usize> {
        let flags = long(inode, 32);
        let kind = kind(inode);
        let tree = word(inode, 40) == 0xf30a;
        let target = inode[40..100].iter().position(|&b| b == 0);
        let mut problems = Vec::new();
        // One that is reserved and not in use needs no policy.
        if flags & ENCRYPTED != 0 && (mode(inode) != 0 || n >= self.first_inode()) {
            match self.policy_of(inode)? {
                // Without its flag what it holds could not be read, whatever the
                // superblock says of the feature.
                Some(policy) => self.policies.add(n, &policy),
                None => {
                    let text =
                        format!("Inode {n} has encrypt flag but no encryption extended attribute.");
                    let problem = Problem::new(text).line();
                    problems.push((ENCRYPTED, problem.verb("Clear flag", "CLEARED")));
                }
            }
        }
        if flags & FOLDS_CASE != 0 && kind != 2 {
            let text = format!("Inode {n} has the casefold flag set but is not a directory.");
            problems.push((FOLDS_CASE, Problem::new(text).verb("Clear flag", "CLEARED")));
        }
        let folds = flags & FOLDS_CASE != 0 && (kind == 2 || self.looks());
        if folds && self.disk.incompat() & CASEFOLD == 0 {
            let path = if kind == 2 {
                self.path(n)
            } else {
                format!("<{n}>")
            };
            let text = format!(
                "Directory {path} has the casefold flag, but the\ncasefold feature is not enabled."
            );
            problems.push((FOLDS_CASE, Problem::new(text).verb("Clear flag", "CLEARED")));
        }
        if flags & HOLDS_VALUE != 0 && kind == 1 {
            // Whether something leads to it is known when all others were read.
            self.marked.push(n);
        } else if flags & HOLDS_VALUE != 0 {
            let text = format!("Inode {n} has the ea_inode flag set but is not a regular file.");
            problems.push((
                HOLDS_VALUE,
                Problem::new(text).verb("Clear flag", "CLEARED"),
            ));
        }
        if flags & INLINE != 0 && flags & EXTENT_MAP != 0 && tree {
            let text = format!("Inode {n} has extent header but inline data flag is set.");
            problems.push((INLINE, Problem::new(text).line()));
        }
        if kind == 7 && flags & EXTENT_MAP != 0 && !tree && target == Some(long(inode, 4)) {
            let text = format!("Fast symlink {n} has EXTENT_FL set.");
            problems.push((EXTENT_MAP, Problem::new(text).clear()));
        }
        let mut left = flags;
        for (flag, problem) in problems {
            let cleared = self.ask(problem.stop())?;
            if cleared || self.looks() {
                left &= !flag;
            }
            if cleared {
                put32(inode, 32, left);
            }
        }
        Ok(left)
    }
    /// The flags of inodes that belong to features which the volume does not have, and
    /// without which it cannot be read.
    pub fn foreign(&self) -> usize {
        let incompat = self.disk.incompat();
        [(INLINE_DATA, INLINE), (CASEFOLD, FOLDS_CASE)]
            .into_iter()
            .filter(|&(feature, _)| incompat & feature == 0)
            .fold(0, |flags, (_, flag)| flags | flag)
    }
    /// How a file is encrypted, by its attribute for that, even if others beside it are
    /// damaged. Nothing of it is a secret.
    fn policy_of(&mut self, inode: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut lists = Vec::new();
        let at = 128
            + if inode.len() > 128 {
                word(inode, 128)
            } else {
                0
            };
        if at % 4 == 0
            && inode
                .get(at..at + 8)
                .is_some_and(|m| long(m, 0) == ATTRIBUTES)
        {
            lists.push((inode.to_vec(), at + 4));
        }
        if let Some(at) = self.attributes_at(inode) {
            let block = self.block(at)?;
            if long(&block, 0) == ATTRIBUTES {
                lists.push((block, 32));
            }
        }
        let values = self.has_values();
        for (mut data, at) in lists {
            let base = if at == 32 { 0 } else { at };
            replace(&mut data, at, base, values);
            sift(&mut data, at, base, values);
            let mut found = attributes(&data, at, base).unwrap_or_default().into_iter();
            if let Some(policy) = found.find(|a| a.name == b"c") {
                return Ok(Some(policy.value));
            }
        }
        Ok(None)
    }
    /// Whether an inode holds the root of a tree of extents, and does not say so.
    fn unmarked(&self, inode: &[u8]) -> bool {
        let root = &inode[40..100];
        matches!(kind(inode), 1 | 2)
            && !has_extents(inode)
            && self.disk.incompat() & EXTENTS != 0
            && word(root, 0) == 0xf30a
            && word(root, 4) == 4
            && word(root, 2) <= 4
            && word(root, 6) <= 5
    }
    /// Ask about the size and the count of blocks, when they are not what the
    /// blocks of the inode show.
    fn sizes(
        &mut self,
        n: usize,
        inode: &mut Vec<u8>,
        kind: u8,
        walk: &Walk,
        own: usize,
        resize: bool,
    ) -> Result<()> {
        if walk.broken && !self.looks() {
            return Ok(());
        }
        let size = self.disk.size;
        let said = long(inode, 4) | long(inode, 108) << 32;
        let special = matches!(kind, 3..=6);
        let whole = walk.end * size;
        let wrong = match kind {
            // This was asked about already.
            _ if is_inline(inode) => false,
            2 => said != whole,
            // Its checksums follow it.
            1 if long(inode, 32) & VERIFIED != 0 => said > self.longest(has_extents(inode)),
            1 => {
                walk.written > 0 && said / size < walk.written - 1
                    || said > self.longest(has_extents(inode))
            }
            _ => special && said != 0,
        };
        let count = walk.count + own;
        let blocks = self.disk.held(inode) != count
            || !self.disk.whole_blocks(inode) && !long(inode, 28).is_multiple_of(size / 512);
        if n == 7 && !resize {
            return Ok(());
        }
        if (wrong || blocks) && !self.looks() && !self.confirmed(n, kind)? {
            let text = format!(
                "Inode {n} may have the wrong type: its size or its blocks do not fit, and its name does not confirm the type."
            );
            return self.hide(Problem::new(text).line().stop());
        }
        if wrong {
            let (text, right) = if special {
                (
                    format!("Special (device/socket/fifo) inode {n} has non-zero size."),
                    0,
                )
            } else {
                let right = if kind == 2 {
                    whole
                } else {
                    walk.written * size
                };
                (
                    format!("Inode {n}, i_size is {said}, should be {right}."),
                    right,
                )
            };
            if self.ask(Problem::new(text))? {
                put32(inode, 4, right & 0xffff_ffff);
                put32(inode, 108, right >> 32);
            }
        }
        if blocks {
            self.said_blocks(n, inode, count)?;
        }
        Ok(())
    }
    fn said_blocks(&mut self, n: usize, inode: &mut [u8], count: usize) -> Result<()> {
        let unit = if self.disk.whole_blocks(inode) {
            1
        } else {
            self.disk.size / 512
        };
        let said = long(inode, 28) | word(inode, 0x74) << 32;
        if said != count * unit {
            let text = format!("Inode {n}, i_blocks is {said}, should be {}.", count * unit);
            if self.ask(Problem::new(text))? {
                self.hold(inode, count);
            }
        }
        Ok(())
    }
    /// How long a file can be. An extent counts its blocks in 32 bits.
    fn longest(&self, extents: bool) -> usize {
        if extents {
            return (self.disk.size << 32) - 1;
        }
        let per = self.disk.size / 4;
        (12 + per + per * per + per * per * per) * self.disk.size
    }
    /// One wrong bit turns a file into a socket, whose size and blocks would be
    /// cleared, and its data freed. What the type of a special file decides is
    /// repaired only if every name confirms the type. Of the others, a file and a
    /// symbolic link can stand for each other, whose blocks mean different things.
    fn confirmed(&mut self, n: usize, kind: u8) -> Result<bool> {
        if n < self.first_inode() || self.is_kept(n) {
            return Ok(true);
        }
        if self.disk.incompat() & FILETYPE == 0 {
            return Ok(!matches!(kind, 3..=6));
        }
        let said = self.names()?[n];
        Ok(match kind {
            3..=6 => said == 1 << kind,
            7 => said & !(1 << 7 | 1) == 0,
            _ => said & 1 << 7 == 0,
        })
    }
    /// Which types the entries of all directories give each inode. That of inode 0
    /// says whether a directory could not be read.
    pub fn names(&mut self) -> Result<&[u8]> {
        if self.named.is_none() {
            self.named = Some(self.read_names()?);
        }
        Ok(self.named.as_deref().unwrap_or_default())
    }
    fn read_names(&mut self) -> Result<Vec<u8>> {
        let mut named = vec![0; self.inodes() + 1];
        // The inodes that are directories, or were.
        let mut found = vec![false; named.len()];
        let bytes = self.disk.inode_bytes();
        for g in 0..self.count() {
            let group = self.group(g);
            if group.says(INODES_UNUSED) {
                continue;
            }
            let table = self.run(group.table, self.disk.table)?;
            for (i, inode) in table.chunks_exact(bytes).take(self.disk.ipg).enumerate() {
                if self.has_values() && kind(inode) != 0 && !self.is_gone(inode) {
                    // An attribute leads to its value as a name does to a file.
                    for v in self.values_of(inode).0 {
                        if let Some(kinds) = named.get_mut(v) {
                            *kinds |= 1 << 1;
                        }
                    }
                }
                if kind(inode) != 2 {
                    continue;
                }
                let n = g * self.disk.ipg + i + 1;
                found[n] = true;
                if self.is_gone(inode) {
                    continue;
                }
                let mut entries = Vec::new();
                if is_inline(inode) {
                    let b = self.inline_page(n)?;
                    if self.disk.listed(&b, false, &mut entries).is_err() {
                        named[0] = 1;
                    }
                }
                // What cannot be read names nothing.
                let Ok(runs) = self.disk.map(self.f, n, inode) else {
                    named[0] = 1;
                    continue;
                };
                for run in runs {
                    if !matches!(run.place, super::super::files::Use::Data(_)) {
                        continue;
                    }
                    for b in run.block..run.block + run.count {
                        let block = self.block(b)?;
                        if self.disk.listed(&block, false, &mut entries).is_err() {
                            named[0] = 1;
                        }
                    }
                }
                for entry in &entries {
                    // Its own "." does not show that anything leads to it.
                    if entry.inode == 0 || entry.inode == n {
                        continue;
                    }
                    if let Some(kinds) = named.get_mut(entry.inode) {
                        *kinds |= 1 << (entry.kind & 7);
                    }
                }
            }
        }
        // The names in one whose own type is damaged, or whose group says that it
        // was never used, are missing as well. Not every volume says in a name that it
        // is one of a directory.
        let ipg = self.disk.ipg;
        let unused = (0..self.count()).map(|g| self.group(g).says(INODES_UNUSED));
        let unused: Vec<_> = unused.collect();
        if (1..named.len())
            .any(|n| named[n] & 1 << 2 != 0 && !found[n] || named[n] != 0 && unused[(n - 1) / ipg])
        {
            named[0] = 1;
        }
        Ok(named)
    }
    /// Whether a symbolic link has a target that ends where its size says. One
    /// that fits in the inode belongs there.
    pub fn is_link(&mut self, inode: &[u8], short: bool) -> Result<bool> {
        let size = long(inode, 4);
        if size == 0 || long(inode, 108) != 0 {
            return Ok(false);
        }
        // An encrypted one begins with its length.
        let sealed = long(inode, 32) & ENCRYPTED != 0;
        let ends = |target: &[u8]| {
            if sealed {
                return word(target, 0) + 2;
            }
            target.iter().position(|&b| b == 0).unwrap_or(target.len())
        };
        if is_inline(inode) {
            let target = self.disk.inline(inode).unwrap_or_default();
            return Ok(!sealed && ends(&target) == size);
        }
        if short {
            return Ok(size < 60 && ends(&inode[40..100]) == size);
        }
        if size < 60 || size >= self.disk.size {
            return Ok(false);
        }
        let runs = self.disk.map(self.f, 0, inode).unwrap_or_default();
        let first = runs.iter().find_map(|run| match run.place {
            super::super::files::Use::Data(0) => Some(run.block),
            _ => None,
        });
        match first {
            Some(b) => Ok(ends(&self.block(b)?) == size),
            None => Ok(false),
        }
    }
    fn index_flag(&mut self, n: usize, inode: &mut Vec<u8>, kind: u8) -> Result<()> {
        let without = self.disk.compat() & INDEXES == 0;
        if kind == 2 && !without {
            let own = self.pages.iter().rev().take_while(|page| page.node == n);
            let first = own.last().filter(|page| page.index == 0).map(|p| p.block);
            return first.map_or(Ok(()), |first| self.index_root(n, inode, first));
        }
        let text = if kind == 2 {
            format!("Inode {n} has INDEX_FL flag set on filesystem without htree support.")
        } else {
            format!("Inode {n} has INDEX_FL flag set but is not a directory.")
        };
        if self.ask(Problem::new(text).line().index())? {
            let flags = long(inode, 32) & !INDEX;
            put32(inode, 32, flags);
            if kind == 2 {
                self.stage_inode(n, inode.clone())?;
                self.flatten(n)?;
            }
        }
        Ok(())
    }

    /// Say that blocks do not lie in their clusters as in the file. They get others.
    fn crooked(&mut self, n: usize, (first, block, count): (usize, usize, usize)) -> Result<()> {
        self.told(&format!(
            "Inode {n} logical block {first} (physical block {block}) violates cluster allocation rules.\nWill fix in pass 1B."
        ))?;
        self.twice.claim(block, count, |_| {});
        let need = (first % self.disk.ratio + count).next_multiple_of(self.disk.ratio);
        *self.crooked.entry(n).or_default() += need;
        Ok(())
    }
    /// Note blocks that an inode uses, unless they cannot be its own.
    fn claim(&mut self, block: usize, count: usize) {
        let twice = &mut self.twice;
        self.blocks.claim(block, count, |run| {
            twice.claim(run.start, run.len(), |_| {})
        });
    }
    pub fn exists(&self, block: usize, count: usize) -> bool {
        block >= self.disk.first.max(1)
            && block
                .checked_add(count)
                .is_some_and(|end| end <= self.disk.blocks)
    }
    /// What an inode leads to, without what is damaged.
    pub fn lead(&mut self, n: usize, inode: &[u8]) -> Result<Vec<Part>> {
        let mut walk = Walk {
            quiet: true,
            limit: self.limit(n, inode)?,
            ..Walk::default()
        };
        let link = kind(inode) == 7 && {
            let own = usize::from(attribute_block(inode) != 0) * self.disk.ratio;
            self.disk.fast_link(inode).is_some()
                || !has_extents(inode) && self.disk.held(inode) == own
        };
        if n != 1 && (link || is_inline(inode) || !matches!(kind(inode), 1 | 2 | 7)) {
            return Ok(Vec::new());
        }
        if has_extents(inode) {
            self.extent_blocks(n, inode, &mut walk)?;
        } else {
            self.pointer_blocks(n, inode, &mut walk)?;
        }
        Ok(walk.parts)
    }
    /// Ask whether to do without a damaged part of a list of blocks.
    fn agree(&mut self, walk: &mut Walk, problem: impl FnOnce() -> Problem) -> Result<bool> {
        if walk.quiet {
            return Ok(true);
        }
        let yes = self.must(problem().stop())?;
        walk.mended |= yes;
        walk.broken |= !yes;
        Ok(yes)
    }
    /// How many blocks hold all of a symbolic link or of the value of an attribute, if
    /// what they hold proves it.
    fn limit(&mut self, n: usize, inode: &[u8]) -> Result<Option<usize>> {
        Ok(match kind(inode) {
            7 if self.is_link(inode, false)? => Some(1),
            1 if long(inode, 32) & HOLDS_VALUE != 0 => self.length_of_value(n, inode),
            _ => None,
        })
    }
    /// Whether a block of such a file is left out, because the file is whole
    /// without it.
    fn exceeds(&mut self, n: usize, at: usize, block: usize, walk: &mut Walk) -> Result<bool> {
        if walk.quiet {
            return Ok(true);
        }
        let yes = match walk.excess {
            Some(yes) => yes,
            None => {
                let text = format!("Inode {n} is too big.");
                let problem = Problem::new(text).verb("Truncate", "TRUNCATED");
                let yes = self.agree(walk, || problem)?;
                *walk.excess.insert(yes)
            }
        };
        let what = if walk.limit == Some(1) {
            "symlink"
        } else {
            "file"
        };
        let text = format!("Block #{at} ({block}) causes {what} to be too big.");
        self.cleared(&text, yes)?;
        Ok(yes)
    }
    /// Note a block that leads to others.
    fn leads(&mut self, n: usize, block: usize, place: (usize, usize), walk: &mut Walk) {
        if !walk.quiet {
            if n != 7 || self.disk.ratio == 1 || !self.fixed.has(block) {
                self.claim(block, 1);
            }
            return;
        }
        walk.parts.push(Part {
            first: None,
            block,
            count: 1,
            unwritten: false,
            leads: Some(place),
        });
    }
    fn pointer_blocks(&mut self, n: usize, inode: &[u8], walk: &mut Walk) -> Result<()> {
        let per = self.disk.size / 4;
        let mut first = 0;
        for i in 0usize..15 {
            let depth = i.saturating_sub(11);
            self.follow(n, long(inode, 40 + i * 4), depth, first, walk)?;
            first += per.pow(depth as u32);
        }
        Ok(())
    }
    /// Whether a block cannot be a list of pointers, because what leads somewhere in
    /// it does so by chance. A part of a list can be damaged, and the rest of it is all
    /// that a file has: a list leads to blocks that lie near each other.
    fn is_garbled(&self, list: &[u8]) -> bool {
        let pointers: Vec<_> = list.chunks_exact(4).map(|b| long(b, 0)).collect();
        let good = |&pointer: &usize| pointer != 0 && self.exists(pointer, 1);
        let (right, mut wrong): (Vec<usize>, Vec<usize>) = pointers
            .iter()
            .filter(|&&pointer| pointer != 0)
            .partition(|pointer| good(pointer));
        if right.is_empty() {
            return wrong.len() > 8;
        }
        // The same number again and again fills what was lost.
        wrong.sort_unstable();
        wrong.dedup();
        let wrong = wrong.len();
        let near = pointers.windows(2).any(|pair| {
            pair.iter().all(good) && pair[0] != pair[1] && pair[0].abs_diff(pair[1]) < self.disk.per
        });
        // Four times as many as there are in blocks of random numbers.
        let chance = 4 * (right.len() + wrong) * self.disk.blocks >> 32;
        wrong > 8 && !near && right.len() <= chance
    }
    /// Whether a list that may be garbled is one of pointers all the same: what it
    /// leads to was in use, and with that the inode has as many blocks as it says. An
    /// inode can have a million such lists, so that all the others are counted once.
    fn adds_up(
        &mut self,
        n: usize,
        (list, depth): (&[u8], usize),
        walk: &mut Walk,
    ) -> Result<bool> {
        if walk.strict {
            return Ok(false);
        }
        let strict = || Walk {
            quiet: true,
            strict: true,
            ..Walk::default()
        };
        let inode = self.inode(n)?;
        let others = match walk.sound {
            Some(count) => count,
            None => {
                let mut all = strict();
                self.pointer_blocks(n, &inode, &mut all)?;
                *walk.sound.insert(all.count)
            }
        };
        let mut own = strict();
        for pointer in list.chunks_exact(4).map(|b| long(b, 0)) {
            self.follow(n, pointer, depth - 1, 0, &mut own)?;
        }
        let attributes = self.beside(&inode);
        if others + self.disk.ratio + own.count + attributes != self.disk.held(&inode) {
            return Ok(false);
        }
        let mut some = false;
        for pointer in list.chunks_exact(4).map(|b| long(b, 0)) {
            if self.exists(pointer, 1) {
                some = true;
                let g = (pointer - self.disk.first) / self.disk.per;
                let group = self.group(g);
                let at = (pointer - self.disk.span(g).start) / self.disk.ratio;
                let map = self.disk.block_map(self.f, g, &group);
                if !map.is_ok_and(|map| bit(&map, at)) {
                    return Ok(false);
                }
            }
        }
        Ok(some)
    }
    fn follow(
        &mut self,
        n: usize,
        block: usize,
        depth: usize,
        first: usize,
        walk: &mut Walk,
    ) -> Result<()> {
        if block == 0 {
            return Ok(());
        }
        // A file with more blocks than there are leads to some again and again.
        let mut good = self.exists(block, 1) && walk.count < self.disk.blocks;
        let mut list = Vec::new();
        if good && depth > 0 {
            good = !walk.garbled.contains(&(block, depth));
            if good {
                list = self.block(block)?;
                good = !self.is_garbled(&list) || self.adds_up(n, (&list, depth), walk)?;
            }
            if !good {
                walk.garbled.insert((block, depth));
            }
        }
        if !good {
            if walk.quiet {
                return Ok(());
            }
            let yes = match walk.answer {
                Some(yes) => yes,
                None => {
                    let text = format!("Inode {n} has illegal block(s).");
                    let yes = self.agree(walk, || Problem::new(text).clear())?;
                    *walk.answer.insert(yes)
                }
            };
            let what = match depth {
                0 => format!("Illegal block #{first} ({block})"),
                1 => format!("Illegal indirect block ({block})"),
                2 => format!("Illegal double indirect block ({block})"),
                _ => format!("Illegal triple indirect block ({block})"),
            };
            return self.cleared(&format!("{what} in inode {n}."), yes);
        }
        let limit = walk.limit.unwrap_or(usize::MAX);
        if first >= limit && self.exceeds(n, first, block, walk)? {
            return Ok(());
        }
        if depth == 0 {
            let part = Part {
                first: Some(first),
                block,
                count: 1,
                unwritten: false,
                leads: None,
            };
            self.data(n, part, walk)?;
            return Ok(());
        }
        self.leads(n, block, (depth, first), walk);
        walk.run(block, 1, self.disk.ratio);
        let span = (self.disk.size / 4).pow(depth as u32 - 1);
        for (i, pointer) in list.chunks_exact(4).enumerate() {
            let pointer = long(pointer, 0);
            if pointer != 0 {
                self.follow(n, pointer, depth - 1, first + i * span, walk)?;
            }
        }
        Ok(())
    }
    /// Note blocks of the file itself, which for a directory are looked at later.
    fn data(&mut self, n: usize, part: Part, walk: &mut Walk) -> Result<()> {
        let Part {
            first: Some(first),
            block,
            count,
            unwritten,
            ..
        } = part
        else {
            return Ok(());
        };
        // Each block of the room for more groups counts as a cluster.
        let (held, fits) = if n == 7 {
            (block..block + count * self.disk.ratio, true)
        } else {
            walk.last.lead(&self.disk, first, block, count)
        };
        if walk.quiet {
            walk.parts.push(part);
        } else if n != 7 || self.disk.ratio == 1 {
            self.claim(held.start, held.len());
        }
        if !fits && !walk.quiet {
            self.crooked(n, (first, block, count))?;
        }
        walk.run(block, count, held.len());
        if first > walk.end {
            walk.gap.get_or_insert((first, walk.end));
        }
        walk.held += count;
        walk.end = first + count;
        if !unwritten {
            walk.written = walk.end;
        }
        if !walk.quiet && self.nodes.state(n) & KIND == 2 {
            let alone = if first == 0 { 1 } else { count };
            for (at, count) in [(0, alone), (alone, count - alone)] {
                let (index, block) = (first + at, block + at);
                match self.pages.last_mut() {
                    _ if count == 0 => {}
                    Some(last)
                        if last.node == n
                            && last.index > 0
                            && last.index + last.count == index
                            && last.block + last.count == block =>
                    {
                        last.count += count;
                    }
                    _ => self.pages.push(Page {
                        node: n,
                        index,
                        block,
                        count,
                    }),
                }
            }
        }
        Ok(())
    }
    fn extent_blocks(&mut self, n: usize, inode: &[u8], walk: &mut Walk) -> Result<()> {
        let mut root = [0; 60];
        root.copy_from_slice(&inode[40..100]);
        let (count, room, depth) = (word(&root, 2), word(&root, 4), word(&root, 6));
        let sound =
            word(&root, 0) == 0xf30a && (1..=4).contains(&room) && count <= room && depth <= 5;
        // A wrong depth has every entry lead somewhere else.
        let fits = sound && (count == 0 || self.fitting(&root, Some(depth))?.0 > 0);
        if !fits {
            let mut other = self.rescue(&root, None)?;
            let bare = self.is_bare(inode);
            if other.is_none() && word(&root, 0) == 0xf30a && bare && length(inode) == 0 {
                // An empty file leads nowhere, whatever else its header says.
                let mut empty = vec![0; root.len()];
                put(&mut empty, 0, 0xf30a);
                put(&mut empty, 4, 4);
                other = Some(empty);
            }
            if other.is_some() || !sound {
                let text = format!("Inode {n} has corrupt extent header.");
                let problem = Problem::new(text);
                let Some(other) = other else {
                    if n < self.first_inode() && !walk.quiet {
                        walk.broken = true;
                        return self.hide(problem.clear_inode().stop());
                    }
                    walk.gone = self.agree(walk, || problem.clear_inode())?;
                    return Ok(());
                };
                if !self.agree(walk, || problem)? {
                    return Ok(());
                }
                root.copy_from_slice(&other);
            }
        }
        let depth = word(&root, 6);
        let seed = self.seed(n, inode);
        self.node(n, &root, (0, depth), seed, walk)
    }
    /// How many entries of a node, from the first on, can be true of a tree that is
    /// so deep from there, and how deep that is.
    fn fitting(&mut self, node: &[u8], depth: Option<usize>) -> Result<(usize, usize)> {
        let (mut leaves, mut inner, mut below) = (0, 0, depth.and_then(|d| d.checked_sub(1)));
        let mut end = 0;
        if depth.is_none_or(|depth| depth == 0) {
            for entry in node[12..].chunks_exact(12) {
                let (first, length) = (long(entry, 0), word(entry, 4));
                let count = if length > 0x8000 {
                    length - 0x8000
                } else {
                    length
                };
                let block = long(entry, 8) | word(entry, 6) << 32;
                if count == 0 || first < end || !self.exists(block, count) {
                    break;
                }
                end = first + count;
                leaves += 1;
            }
        }
        if leaves == 0 && depth != Some(0) {
            for entry in node[12..].chunks_exact(12) {
                let at = long(entry, 4) | word(entry, 8) << 32;
                if !self.exists(at, 1) {
                    break;
                }
                let child = self.block(at)?;
                let found = word(&child, 6);
                if word(&child, 0) != 0xf30a || found > 4 || *below.get_or_insert(found) != found {
                    break;
                }
                inner += 1;
            }
        }
        Ok(if leaves > 0 {
            (leaves, 0)
        } else {
            (inner, below.map_or(0, |below| below + 1))
        })
    }
    /// A node whose header is damaged, with one that fits its entries.
    fn rescue(&mut self, node: &[u8], depth: Option<usize>) -> Result<Option<Vec<u8>>> {
        let room = if node.len() == 60 {
            4
        } else {
            (node.len() - 12) / 12
        };
        let (found, depth) = self.fitting(node, depth)?;
        if found == 0 {
            return Ok(None);
        }
        let said = word(node, 2);
        let count = if (1..=found).contains(&said) {
            said
        } else {
            found
        };
        let mut node = node.to_vec();
        for (at, value) in [(0, 0xf30a), (2, count), (4, room), (6, depth)] {
            put(&mut node, at, value);
        }
        Ok(Some(node))
    }
    /// Go through a node of a tree of extents, so many steps from the root and
    /// from the leaves.
    fn node(
        &mut self,
        n: usize,
        node: &[u8],
        (level, depth): (usize, usize),
        seed: u32,
        walk: &mut Walk,
    ) -> Result<()> {
        let entries: Vec<_> = node[12..].chunks_exact(12).take(word(node, 2)).collect();
        for (i, entry) in entries.iter().enumerate() {
            let first = long(entry, 0);
            if depth == 0 {
                let later: Vec<_> = entries[i + 1..].iter().map(|e| long(e, 0)).collect();
                self.extent(n, entry, &later, walk)?;
                continue;
            }
            let at = long(entry, 4) | word(entry, 8) << 32;
            let mut child = if self.exists(at, 1) && walk.count < self.disk.blocks {
                self.block(at)?
            } else {
                vec![0; self.disk.size]
            };
            let (count, room) = (word(&child, 2), word(&child, 4));
            if word(&child, 0) != 0xf30a
                || count > room
                || count == 0
                || 16 + 12 * room > child.len()
                || word(&child, 6) != depth - 1
            {
                let text = format!("Inode {n} has an invalid extent node (blk {at}, lblk {first})");
                let problem = Problem::new(text).line();
                let Some(other) = self.rescue(&child, Some(depth - 1))? else {
                    self.agree(walk, || problem.clear())?;
                    continue;
                };
                if !self.agree(walk, || problem)? {
                    continue;
                }
                child = other;
            }
            let end = 12 + 12 * word(&child, 4);
            self.leads(n, at, (depth, first), walk);
            walk.count += self.disk.ratio;
            let below = long(&child, 12);
            if below != first && !walk.quiet {
                let text = format!(
                    "Interior extent node level {level} of inode {n}:\nLogical start {first} does not match logical start {below} at next level."
                );
                walk.mended |= self.ask(Problem::new(text).stop())?;
            }
            let before = (walk.mended, walk.broken);
            (walk.mended, walk.broken) = (false, false);
            self.node(n, &child, (level + 1, depth - 1), seed, walk)?;
            let sound = !walk.broken && !walk.mended;
            walk.mended |= before.0;
            walk.broken |= before.1;
            if sound
                && !walk.quiet
                && self.disk.has_sums()
                && crc32c(seed, &child[..end]) as usize != long(&child, end)
            {
                let last = &child[12 * word(&child, 2)..];
                let (what, place, len) = if depth == 1 {
                    let length = word(last, 4);
                    (
                        "extent",
                        long(last, 8) | word(last, 6) << 32,
                        if length > 0x8000 {
                            length - 0x8000
                        } else {
                            length
                        },
                    )
                } else {
                    ("extent", long(last, 4) | word(last, 8) << 32, 0)
                };
                let text = format!(
                    "Inode {n} extent block passes checks, but checksum does not match {what}\n\t(logical block {}, physical block {place}, len {len})",
                    long(last, 0)
                );
                if self.ask(Problem::new(text).line().quiet())? {
                    self.stage_node(at, child, seed);
                }
            }
        }
        Ok(())
    }
    fn is_folder(&self, n: usize) -> bool {
        self.nodes.state(n) & KIND == 2
    }
    /// Check an extent, which `later` ones follow at their places in the file.
    fn extent(&mut self, n: usize, entry: &[u8], later: &[usize], walk: &mut Walk) -> Result<()> {
        let (first, said) = (long(entry, 0), word(entry, 4));
        let block = long(entry, 8) | word(entry, 6) << 32;
        // More than 32768 stands for an extent that was never written.
        let mut unwritten = said > 0x8000;
        let mut count = if unwritten { said - 0x8000 } else { said };
        if unwritten && self.is_folder(n) {
            let text =
                format!("Directory inode {n} has extent marked uninitialized at block {first}.");
            if walk.quiet || self.ask(Problem::new(text))? {
                (unwritten, walk.mended) = (false, true);
            }
        }
        // One that reaches past the end of the disk, or over more than one other, is
        // longer than it was.
        let mut most = count.min(self.disk.blocks.saturating_sub(block));
        if most < count && first == 0 && later.is_empty() {
            // The count of blocks can still say how long the only one was.
            let inode = self.inode(n)?;
            let own = self.beside(&inode);
            let held = self.disk.held(&inode).saturating_sub(own);
            if word(&inode, 46) == 0 && (1..most).contains(&held) {
                most = held;
            }
        }
        if let Some(&next) = later.first().filter(|&&next| next < first + count) {
            let size = length(&self.inode(n)?).div_ceil(self.disk.size);
            if later.get(1).is_some_and(|&b| b > next && b < first + count)
                || next > first && next < size && size < first + count
            {
                most = most.min(next.saturating_sub(first));
            }
        }
        let wrong = if count == 0 {
            Some(format!(
                "Inode {n} has zero length extent\n\t(invalid logical block {first}, physical block {block})"
            ))
        } else if most < count
            || !self.exists(block, count)
            || first + count > 0xffff_ffff
            // A file with more blocks than there are leads to some again and again.
            || walk.count + count > self.disk.blocks
        {
            Some(format!(
                "Inode {n} has an invalid extent\n\t(logical block {first}, invalid physical block {block}, len {count})"
            ))
        } else if first < walk.end {
            Some(format!(
                "Inode {n} has out of order extents\n\t(invalid logical block {first}, physical block {block}, len {count})"
            ))
        } else {
            None
        };
        if let Some(text) = wrong {
            // One that starts behind the end of the file holds none of it.
            let inside = first == 0 || first < length(&self.inode(n)?).div_ceil(self.disk.size);
            let cut = (1..count).contains(&most)
                && inside
                && first >= walk.end
                && self.exists(block, most)
                && walk.count + most <= self.disk.blocks;
            let problem = Problem::new(text).line();
            if first < walk.end && count > 0 && most == count && self.is_folder(n) {
                // Nothing depends on the order of the blocks of a directory.
                if self.agree(walk, || problem)? {
                    let part = Part {
                        first: Some(walk.end),
                        block,
                        count,
                        unwritten,
                        leads: None,
                    };
                    self.data(n, part, walk)?;
                }
                return Ok(());
            }
            let problem = if cut {
                problem.verb("Shorten", "SHORTENED")
            } else {
                problem.clear()
            };
            if !self.agree(walk, || problem)? || !cut {
                return Ok(());
            }
            count = most;
        }
        let limit = walk.limit.unwrap_or(usize::MAX);
        if first >= limit && self.exceeds(n, first, block, walk)? {
            return Ok(());
        }
        if first < limit
            && count > limit - first
            && self.exceeds(n, limit, block + limit - first, walk)?
        {
            count = limit - first;
        }
        let part = Part {
            first: Some(first),
            block,
            count,
            unwritten,
            leads: None,
        };
        self.data(n, part, walk)?;
        Ok(())
    }

    /// Check the attributes behind the fields of a large inode.
    /// The answer is how many blocks values take that have inodes.
    fn inner_attributes(&mut self, n: usize, inode: &mut [u8]) -> Result<usize> {
        if inode.len() <= 128 {
            return Ok(0);
        }
        let at = 128 + word(inode, 128);
        if at + 8 > inode.len() || at % 4 != 0 || long(inode, at) != ATTRIBUTES {
            return Ok(0);
        }
        let values = self.leads_to_values(n, inode, at + 4)?;
        let mut new = inode.to_vec();
        if replace(&mut new, at + 4, at + 4, values) {
            let text =
                format!("Inode {n} has an extended attribute whose value is said to be elsewhere.");
            if self.ask(Problem::new(text).line().stop())? {
                inode.copy_from_slice(&new);
            }
        }
        let text = match flaw(inode, at + 4, at + 4, values) {
            None => return self.inner_values(n, inode, at),
            Some(Flaw::Size(size)) => format!(
                "Extended attribute in inode {n} has a value size ({size}) which is invalid"
            ),
            Some(Flaw::Name | Flaw::Room) => {
                format!("Inode {n} extended attribute is corrupt (allocation collision).")
            }
        };
        // What can be told from the rest stays.
        let mut new = inode.to_vec();
        let left = sift(&mut new, at + 4, at + 4, values);
        if self.ask(Problem::new(text).sift(left).stop())? {
            if !left {
                new[at..].fill(0);
            }
            if is_inline(&new) && !has_rest(&new) {
                // There is always one for the rest of the data.
                add_rest(&mut new);
                let size = long(&new, 4).min(SMALL);
                put32(&mut new, 4, size);
            }
            inode.copy_from_slice(&new);
            // What its flags need may be gone.
            self.redo |= long(inode, 32) & ENCRYPTED != 0;
            return self.inner_values(n, inode, at);
        }
        Ok(0)
    }
    fn inner_values(&mut self, n: usize, inode: &mut [u8], at: usize) -> Result<usize> {
        // A list may have been empty before, which is no fault.
        let some = long(inode, at + 4) != 0;
        let (values, blocks, _) = self.check_values(n, inode, at + 4, at + 4, true)?;
        if some && long(inode, at + 4) == 0 {
            inode[at..].fill(0);
        }
        self.uses(&values);
        Ok(blocks)
    }
    /// The block of attributes that an inode names. Its upper half counts only where
    /// blocks have 64 bits.
    pub fn named_attributes(&self, inode: &[u8]) -> usize {
        if self.disk.incompat() & WIDE != 0 {
            attribute_block(inode)
        } else {
            long(inode, 104)
        }
    }
    /// The same, if there is such a block.
    pub fn attributes_at(&self, inode: &[u8]) -> Option<usize> {
        Some(self.named_attributes(inode)).filter(|&at| at != 0 && self.exists(at, 1))
    }
    /// Check the block of attributes that an inode names, and say how many
    /// blocks it adds.
    fn attribute_block(&mut self, n: usize, inode: &mut [u8], state: &mut u8) -> Result<usize> {
        let at = self.named_attributes(inode);
        if at == 0 {
            return Ok(0);
        }
        if !self.exists(at, 1) {
            *state |= ODD;
            return Ok(0);
        }
        if let Some(shared) = self.shared.get_mut(&at) {
            shared.found += 1;
            let (values, blocks) = (shared.values.clone(), shared.blocks);
            self.uses(&values);
            return Ok(self.disk.ratio + blocks);
        }
        let block = self.block(at)?;
        let mut new = block.clone();
        let values = long(&block, 0) == ATTRIBUTES && self.leads_to_values(n, &block, 32)?;
        let (problem, left) = if long(&block, 0) != ATTRIBUTES {
            let text = format!("Inode {n} has a bad extended attribute block {at}.");
            (Some(text), false)
        } else {
            // The rest of the block says whether there is more than one of them.
            put32(&mut new, 8, 1);
            replace(&mut new, 32, 0, values);
            let damaged = flaw(&block, 32, 0, values);
            let left = damaged.is_none() || sift(&mut new, 32, 0, values);
            let text = if long(&block, 8) != 1 {
                Some(format!("Extended attribute block {at} has h_blocks > 1."))
            } else {
                damaged.map(|flaw| {
                    let what = if matches!(flaw, Flaw::Name) {
                        "invalid name"
                    } else {
                        "allocation collision"
                    };
                    format!("Extended attribute block {at} is corrupt ({what}).")
                })
            };
            (text, left)
        };
        let mut sound = problem.is_none();
        let (mut values, mut blocks) = (Vec::new(), 0);
        if let Some(text) = problem {
            if !self.ask(Problem::new(text).sift(left).stop())? {
                self.claim(at, 1);
                return Ok(self.disk.ratio);
            }
            self.redo |= long(inode, 32) & ENCRYPTED != 0;
            if !left {
                put32(inode, 104, 0);
                put(inode, 118, 0);
                let held = self.disk.held(inode).saturating_sub(self.disk.ratio);
                self.hold(inode, held);
                return Ok(0);
            }
            // The hash of all attributes: zero stands for one that is not known.
            put32(&mut new, 12, 0);
            self.stage_attributes(at, new.clone());
        }
        if long(&new, 0) == ATTRIBUTES {
            let proved = self.disk.has_sums() && self.attribute_sum(at, &block) == long(&block, 16);
            let changed;
            (values, blocks, changed) = self.check_values(n, &mut new, 32, 0, proved)?;
            if long(&new, 32) == 0 && changed {
                put32(inode, 104, 0);
                put(inode, 118, 0);
                return Ok(0);
            }
            if changed {
                put32(&mut new, 12, 0);
                self.stage_attributes(at, new.clone());
                sound = false;
            }
            self.uses(&values);
        }
        self.claim(at, 1);
        if sound && self.disk.has_sums() && self.attribute_sum(at, &block) != long(&block, 16) {
            let text = format!(
                "Inode {n} extended attribute block {at} passes checks, but checksum does not match block."
            );
            if self.ask(Problem::new(text))? {
                self.stage_attributes(at, block.clone());
            }
        }
        self.shared.insert(
            at,
            Shared {
                said: long(&block, 4),
                found: 1,
                values,
                blocks,
            },
        );
        Ok(self.disk.ratio + blocks)
    }
    /// Compare how many inodes share each block of attributes with what it says.
    fn shared_attributes(&mut self) -> Result<()> {
        let compat = self.disk.compat();
        if compat & ATTRIBUTE_BLOCKS == 0 && !self.shared.is_empty() {
            // Good blocks of attributes say more than one bit does.
            let text = "Superblock ext_attr flag is clear, but inodes have blocks of attributes.";
            if self.ask(Problem::new(text).line().stop())? {
                put32(&mut self.disk.sb, 92, compat | ATTRIBUTE_BLOCKS);
            }
        }
        let wrong: Vec<_> = self
            .shared
            .iter()
            .filter(|(_, shared)| shared.said != shared.found)
            .map(|(&at, shared)| (at, shared.said, shared.found))
            .collect();
        for (at, said, found) in wrong {
            let text = format!(
                "Extended attribute block {at} has reference count {said}, should be {found}."
            );
            // An inode that could not be read may share the block as well.
            if self.tally.hidden && !self.looks() {
                return Ok(());
            }
            if self.ask(Problem::new(text).stop())? {
                let mut block = self.block(at)?;
                put32(&mut block, 4, found);
                self.stage_attributes(at, block);
            }
        }
        Ok(())
    }
}

#[test]
fn values_of_attributes_do_not_overlap() {
    // Two entries with names of one byte, and their values at the end.
    let mut block = vec![0; 256];
    for (at, place, size) in [(32, 252, 4), (52, 240, 12)] {
        block[at] = 1;
        block[at + 1] = 1;
        put(&mut block, at + 2, place);
        put32(&mut block, at + 8, size);
        block[at + 16] = b'a';
    }
    assert!(flaw(&block, 32, 0, false).is_none());
    put32(&mut block, 60, 13);
    assert!(matches!(flaw(&block, 32, 0, false), Some(Flaw::Room)));
    put32(&mut block, 60, 500);
    assert!(matches!(flaw(&block, 32, 0, false), Some(Flaw::Size(500))));
    put32(&mut block, 60, 12);
    // A value inside the list of entries, and a list without an end.
    put(&mut block, 54, 60);
    assert!(matches!(flaw(&block, 32, 0, false), Some(Flaw::Room)));
    assert!(matches!(flaw(&[1; 256], 32, 0, false), Some(Flaw::Room)));
    // One without a prefix goes, and the other one stays.
    put(&mut block, 54, 240);
    block[53] = 0;
    assert!(matches!(flaw(&block, 32, 0, false), Some(Flaw::Name)));
    assert!(sift(&mut block, 32, 0, false) && flaw(&block, 32, 0, false).is_none());
    assert_eq!((long(&block, 52), block[33]), (0, 1));
}
