//! Values of attributes that have an inode of their own, because they are too long to lie beside
//! the names: see "Extended Attribute Inodes" and "Extended Attributes" in the kernel.org ext4
//! documentation. No directory names such an inode. It counts the attributes that lead to it in
//! place of a time, and has the checksum of the value in place of another one.
use super::super::files::{attribute_block, extra, has_extents, mode, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::inodes::kind;
use super::maps::USED;
use super::volume::Volume;
use super::Problem;
use crate::crc::crc32c;
use crate::hash::{attribute, attribute_signed};
use std::collections::{BTreeMap, BTreeSet};

/// How long a value can be.
const LONGEST: usize = 1 << 24;

/// Where the entries of a list of attributes begin, up to the first that is cut off.
pub(super) fn entries(data: &[u8], mut at: usize) -> Vec<usize> {
    let mut found = Vec::new();
    while let Some(entry) = data.get(at..at + 16).filter(|e| long(e, 0) != 0) {
        found.push(at);
        at += (16 + usize::from(entry[0])).next_multiple_of(4);
    }
    found
}
/// Give the entries of a list the new numbers of inodes, and say whether one changed.
fn renamed(data: &mut [u8], at: usize, moved: &BTreeMap<usize, usize>) -> bool {
    let mut some = false;
    for at in entries(data, at) {
        if let Some(&to) = moved.get(&long(data, at + 4)) {
            put32(data, at + 4, to);
            some = true;
        }
    }
    some
}
/// Whether the hash of an entry is that of its name and of these words. Systems disagree on
/// whether a byte above 127 of a name is negative.
fn fits(entry: &[u8], words: &[u8], hash: usize) -> bool {
    let name = &entry[16..];
    attribute(name, words) as usize == hash || attribute_signed(name, words) as usize == hash
}
/// The hash that the entry at `at` should have, if it has another one. Its value lies beside it.
pub(super) fn wrong(data: &[u8], at: usize, base: usize) -> Option<usize> {
    let entry = &data[at..at + 16 + usize::from(data[at])];
    let (start, size, hash) = (base + word(entry, 2), long(entry, 8), long(entry, 12));
    let value = if size == 0 {
        &[]
    } else {
        &data[start..start + size.next_multiple_of(4)]
    };
    // Inside an inode it can be missing.
    let right = base > 0 && hash == 0 || fits(entry, value, hash);
    (!right).then(|| attribute(&entry[16..], value) as usize)
}
/// The number of attributes that lead to an inode with a value.
fn users(inode: &[u8]) -> usize {
    long(inode, 12) << 32 | long(inode, 36)
}

impl Volume<'_> {
    pub fn has_values(&self) -> bool {
        self.disk.incompat() & EA_INODES != 0
    }
    /// The inodes with the values of the attributes of an inode, as often as it names them,
    /// and how many blocks those values take. What cannot be read names none.
    pub fn values_of(&mut self, inode: &[u8]) -> (Vec<usize>, usize) {
        let mut found = (Vec::new(), 0);
        if !self.has_values() {
            return found;
        }
        let (size, ratio) = (self.disk.size, self.disk.ratio);
        let mut add = |data: &[u8], at: usize| {
            if data
                .get(at..at + 4)
                .is_none_or(|m| long(m, 0) != ATTRIBUTES)
            {
                return;
            }
            for at in entries(data, if at == 0 { 32 } else { at + 4 }) {
                if long(data, at + 4) != 0 {
                    found.0.push(long(data, at + 4));
                    found.1 += long(data, at + 8).min(LONGEST).div_ceil(size * ratio) * ratio;
                }
            }
        };
        if let Ok(extra) = extra(inode) {
            if inode.len() > 128 {
                add(inode, 128 + extra);
            }
        }
        if let Some(at) = self.attributes_at(inode) {
            if let Ok(block) = self.block(at) {
                add(&block, 0);
            }
        }
        found
    }
    /// How many blocks an inode has beside those of its data.
    pub fn beside(&mut self, inode: &[u8]) -> usize {
        usize::from(attribute_block(inode) != 0) * self.disk.ratio + self.values_of(inode).1
    }
    /// Whether an inode has no other blocks than those of its attributes.
    pub fn is_bare(&mut self, inode: &[u8]) -> bool {
        let block = usize::from(attribute_block(inode) != 0) * self.disk.ratio;
        let held = self.held(inode);
        held == block || self.has_values() && held == block + self.values_of(inode).1
    }
    /// Whether attributes can lead to inodes. If one does, and the volume says that it has no
    /// such inodes, the volume may be wrong.
    pub fn leads_to_values(&mut self, n: usize, data: &[u8], at: usize) -> Result<bool> {
        if self.has_values() {
            return Ok(true);
        }
        let mut some = false;
        for at in entries(data, at) {
            let to = long(data, at + 4);
            some |= to >= self.first_inode()
                && to <= self.inodes()
                && long(&self.inode(to)?, 32) & HOLDS_VALUE != 0;
        }
        if some {
            let text =
                format!("Inode {n} references EA inode but superblock is missing EA_INODE feature");
            if self.ask(Problem::new(text).line())? {
                let incompat = self.disk.incompat() | EA_INODES;
                put32(&mut self.disk.sb, 96, incompat);
                return Ok(true);
            }
        }
        Ok(some)
    }
    /// Check the hashes in a list of attributes that has its entries at `at`, and the values
    /// that have inodes, where `sure` says that it is such a list. Entries whose value is lost go. The answer names the inodes of the
    /// others, says how many blocks they take, and whether the list changed.
    pub fn check_values(
        &mut self,
        n: usize,
        data: &mut [u8],
        at: usize,
        base: usize,
        sure: bool,
    ) -> Result<(Vec<usize>, usize, bool)> {
        let (mut found, mut blocks, mut changed) = (Vec::new(), 0, false);
        let ratio = self.disk.ratio;
        // A block without one right hash can be one of a file.
        let sure = sure
            || entries(data, at)
                .into_iter()
                .any(|at| long(data, at + 4) == 0 && wrong(data, at, base).is_none());
        let mut gone = Vec::new();
        for at in entries(data, at) {
            let end = at + 16 + usize::from(data[at]);
            let entry = data[at..end].to_vec();
            let hash = long(&entry, 12);
            if long(&entry, 4) == 0 {
                let Some(right) = wrong(data, at, base) else {
                    continue;
                };
                let text =
                    format!("Extended attribute in inode {n} has a hash ({hash}) which is invalid");
                let problem = Problem::new(text).line();
                if !sure {
                    if self.ask(problem.clear().stop())? {
                        gone.push(at);
                    }
                } else if self.ask(problem)? {
                    put32(data, at + 12, right);
                    changed = true;
                }
                continue;
            }
            let to = long(&entry, 4);
            match self.check_value(n, &entry)? {
                Some((size, hash)) => {
                    changed |= (size, hash) != (long(&entry, 8), long(&entry, 12));
                    put32(data, at + 8, size);
                    put32(data, at + 12, hash);
                    found.push(to);
                    blocks += size.min(LONGEST).div_ceil(self.disk.size * ratio) * ratio;
                }
                None => gone.push(at),
            }
        }
        if !self.looks() {
            for &at in gone.iter().rev() {
                let next = at + (16 + usize::from(data[at])).next_multiple_of(4);
                let mut end = next;
                if let Some(&last) = entries(data, next).last() {
                    end = last + (16 + usize::from(data[last])).next_multiple_of(4);
                }
                data.copy_within(next..end, at);
                data[at + end - next..end].fill(0);
                changed = true;
            }
        }
        Ok((found, blocks, changed))
    }
    /// How many blocks the value in an inode takes, if its checksum shows that its size is
    /// right, and extents lead to more. Then those are what is wrong.
    pub fn length_of_value(&mut self, v: usize, inode: &[u8]) -> Option<usize> {
        let size = self.disk.size;
        let len = long(inode, 4);
        let count = len.div_ceil(size);
        let more = has_extents(inode)
            && word(inode, 46) == 0
            && inode[52..100]
                .chunks_exact(12)
                .take(word(inode, 42))
                .any(|e| long(e, 0) + word(e, 4) > count);
        if !more || len == 0 || len > LONGEST || long(inode, 108) != 0 {
            return None;
        }
        let mut data = Vec::new();
        let mut sink = |part: Option<&[u8]>, count: usize| {
            match part {
                Some(part) => data.extend_from_slice(part),
                None => data.resize(data.len() + count.min(len), 0),
            }
            if data.len() >= len {
                return Err(bad());
            }
            Ok(())
        };
        let _ = self.disk.contents(self.f, v, inode, &mut sink);
        let value = data.get(..len)?;
        (crc32c(self.disk.seed, value) as usize == long(inode, 8)).then_some(count)
    }
    /// Check the inode with the value of an entry. The answer is the size and the hash that the
    /// entry should have, or nothing if there is no such value.
    fn check_value(&mut self, n: usize, entry: &[u8]) -> Result<Option<(usize, usize)>> {
        let (v, said, hash) = (long(entry, 4), long(entry, 8), long(entry, 12));
        let usable = v >= self.first_inode() && v <= self.inodes() && v != n && !self.is_kept(v);
        let inode = if usable { self.inode(v)? } else { Vec::new() };
        let marked = usable && long(&inode, 32) & HOLDS_VALUE != 0;
        let file = usable && kind(&inode) == 1;
        if !file && !marked || said == 0 || !self.is_live(v, &inode)? {
            let text = format!("Inode {n} has illegal extended attribute value inode {v}.");
            return self.lost_value(text, entry);
        }
        let word = |sum: usize| (sum as u32).to_le_bytes();
        let (flags, sum) = (long(&inode, 32), long(&inode, 8));
        let real = long(&inode, 4) | long(&inode, 108) << 32;
        if marked && file && said == real && fits(entry, &word(sum), hash) {
            return Ok(Some((said, hash)));
        }
        // What the value itself says decides which of the numbers is wrong.
        let mut data = Vec::new();
        let most = said.max(real).min(LONGEST);
        // One that cannot be read says nothing.
        let mut shown = inode.clone();
        put(&mut shown, 0, 0o100600);
        put32(&mut shown, 4, most);
        put32(&mut shown, 108, 0);
        let mut sink = |part: Option<&[u8]>, count: usize| {
            match part {
                Some(part) => data.extend_from_slice(part),
                None => data.resize(data.len() + count.min(most), 0),
            }
            if data.len() > most + self.disk.size {
                return Err(bad());
            }
            Ok(())
        };
        let _ = self.disk.contents(self.f, v, &shown, &mut sink);
        let mut best = None;
        for len in [said, real] {
            let Some(value) = data.get(..len).filter(|value| !value.is_empty()) else {
                continue;
            };
            let right = crc32c(self.disk.seed, value) as usize;
            if fits(entry, &word(right), hash) {
                best = Some((len, right, hash));
                break;
            }
            if marked && right == sum && said == real {
                let hash = attribute(&entry[16..], &word(right)) as usize;
                best = Some((len, right, hash));
            }
        }
        let Some((len, right, new)) = best else {
            if marked && file && fits(entry, &word(sum), hash) {
                // The value is damaged, and nothing says how it was.
                return Ok(Some((said, hash)));
            }
            let text = if marked && file {
                format!("Extended attribute in inode {n} has a hash ({hash}) which is invalid")
            } else {
                format!("Inode {n} has illegal extended attribute value inode {v}.")
            };
            return self.lost_value(text, entry);
        };
        let mut changes = Vec::new();
        if !file {
            let was = mode(&inode);
            let text = format!("EA inode {v} for parent inode {n} has invalid mode (0{was:o}).");
            changes.push((text, 0, 0o100600));
        }
        if !marked {
            let text = format!("EA inode {v} for parent inode {n} missing EA_INODE flag.\n");
            changes.push((text, 32, flags | HOLDS_VALUE));
        }
        if real != len {
            let text = format!("Inode {v}, i_size is {real}, should be {len}.");
            changes.push((text, 4, len));
        }
        if sum != right {
            let text = format!(
                "EA inode {v} has a checksum ({sum}) of its value, which should be {right}."
            );
            changes.push((text, 8, right));
        }
        for (text, at, value) in changes {
            if self.ask(Problem::new(text).after(" "))? {
                self.edit_inode(v, |inode| {
                    if at == 0 {
                        return put(inode, at, value);
                    }
                    put32(inode, at, value);
                    if at == 4 {
                        put32(inode, 108, 0);
                    }
                })?;
                // It may have been read already.
                self.redo = true;
            }
        }
        let (mut size, mut kept) = (said, hash);
        if said != len {
            let text = format!(
                "Extended attribute in inode {n} has a value size ({said}) which is invalid"
            );
            if self.ask(Problem::new(text).line())? {
                size = len;
            }
        }
        if new != hash {
            let text =
                format!("Extended attribute in inode {n} has a hash ({hash}) which is invalid");
            if self.ask(Problem::new(text).line())? {
                kept = new;
            }
        }
        Ok(Some((size, kept)))
    }
    /// Nothing can be told of a value. What is asked about and stays counts as it is.
    fn lost_value(&mut self, text: String, entry: &[u8]) -> Result<Option<(usize, usize)>> {
        let gone = self.ask(Problem::new(text).line().clear().stop())?;
        let stays = !gone && !self.looks();
        Ok(stays.then(|| (long(entry, 8), long(entry, 12))))
    }
    /// An attribute leads to each of these inodes.
    pub fn uses(&mut self, values: &[usize]) {
        for &v in values {
            let count = self.values.entry(v).or_insert(0);
            *count += 1;
            if *count == 1 {
                // It has one link, which is that of all of them.
                self.nodes.link(v);
            }
        }
    }
    /// After the inodes were read: those with a value that no attribute leads to are files.
    pub fn settle_values(&mut self) -> Result<()> {
        for n in std::mem::take(&mut self.marked) {
            if self.values.contains_key(&n) {
                continue;
            }
            let text = format!("Regular filesystem inode {n} has EA_INODE flag set.");
            if self.ask(Problem::new(text).after(" ").clear())? {
                self.edit_inode(n, |inode| {
                    let flags = long(inode, 32) & !HOLDS_VALUE;
                    put32(inode, 32, flags);
                })?;
            }
        }
        Ok(())
    }
    /// Compare how many attributes lead to a value with what its inode says.
    pub fn count_users(&mut self, n: usize) -> Result<()> {
        let Some(&found) = self.values.get(&n) else {
            return Ok(());
        };
        let said = users(&self.inode(n)?);
        if said != found {
            let text =
                format!("Extended attribute inode {n} ref count is {said}, should be {found}.");
            if self.ask(Problem::new(text).after(" "))? {
                self.edit_inode(n, |inode| {
                    put32(inode, 36, found);
                    put32(inode, 12, 0);
                })?;
            }
        }
        Ok(())
    }
    /// Have attributes lead to the inodes that values moved to.
    pub fn lead_to_values(&mut self, last: usize, moved: &BTreeMap<usize, usize>) -> Result<()> {
        let mut done = BTreeSet::new();
        // The state of a new place does not say yet that something is there.
        let new: BTreeSet<_> = moved.values().copied().collect();
        for n in 1..=last {
            if self.nodes.state(n) & USED == 0 && !new.contains(&n) {
                continue;
            }
            let mut inode = self.inode(n)?;
            let was = inode.clone();
            let inner = 128 + extra(&inode)?;
            if inode
                .get(inner..inner + 4)
                .is_some_and(|m| long(m, 0) == ATTRIBUTES)
            {
                renamed(&mut inode, inner + 4, moved);
            }
            if inode != was {
                self.stage_inode(n, inode.clone())?;
            }
            let Some(at) = self.attributes_at(&inode).filter(|&at| done.insert(at)) else {
                continue;
            };
            let mut block = self.block(at)?;
            if renamed(&mut block, 32, moved) {
                self.stage_attributes(at, block);
            }
        }
        Ok(())
    }
    /// A file with attributes goes, or comes back. The answer lists the blocks of the values
    /// that nothing leads to any more, whose inodes are free then.
    pub fn count_values(&mut self, inode: &[u8], more: bool) -> Result<Vec<usize>> {
        let mut free = Vec::new();
        for v in self.values_of(inode).0 {
            let mut value = self.inode(v)?;
            if kind(&value) != 1 || long(&value, 32) & HOLDS_VALUE == 0 {
                return Err(bad());
            }
            let count = users(&value).saturating_add_signed(if more { 1 } else { -1 });
            put32(&mut value, 36, count & 0xffff_ffff);
            put32(&mut value, 12, count >> 32);
            if count == 0 {
                for run in self.disk.map(self.f, v, &value)? {
                    free.extend(run.block..run.block + run.count);
                }
                put(&mut value, 26, 0);
                put32(&mut value, 20, self.time);
                if !self.free_inode(v, false)? {
                    return Err(bad());
                }
            }
            self.stage_inode(v, value)?;
        }
        Ok(free)
    }
}
