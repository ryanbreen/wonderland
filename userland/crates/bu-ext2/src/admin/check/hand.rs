//! More changes that a person asks for by hand: the attributes of a file, single blocks of it,
//! and the bitmaps, the descriptors, and the bytes of the volume as they are. See "Extended
//! Attributes" and "Inode Block" in the kernel.org ext4 documentation.
use super::super::files::{
    attribute_block, extra, has_extents, is_directory, is_inline, ATTRIBUTES,
};
use super::super::layout::*;
use super::super::*;
use super::edit::{refuse, Editor};
use super::inline::{empty, has_rest};
use super::mend::Part;
use super::values::entries;
use crate::crc::crc32c;
use crate::hash::attribute;
use std::collections::BTreeSet;
use std::ops::Range;

/// The longest value that Linux gives a file.
const LONGEST_VALUE: usize = 1 << 16;
const TOO_FAR: &str = "Ext2 file too big";
/// The attribute with the rest of a file that lies in its inode.
const REST: (u8, &[u8]) = (7, b"data");

/// One attribute as it is stored.
#[derive(Clone, PartialEq)]
struct Entry {
    index: u8,
    name: Vec<u8>,
    value: Vec<u8>,
    /// The inode that holds the value instead, how long that is, and the hash of the entry.
    apart: Option<(usize, usize, usize)>,
}
impl Entry {
    fn head(&self) -> usize {
        (16 + self.name.len()).next_multiple_of(4)
    }
    fn takes(&self) -> usize {
        self.head() + self.value.len().next_multiple_of(4)
    }
}
/// The entries that begin at `at`, with values that are counted from `base`.
fn read_entries(data: &[u8], at: usize, base: usize) -> Result<Vec<Entry>> {
    super::super::files::attributes(data, at, base)?;
    let list = entries(data, at).into_iter().map(|at| {
        let (len, size) = (usize::from(data[at]), long(data, at + 8));
        let (apart, start) = (long(data, at + 4), base + word(data, at + 2));
        Entry {
            index: data[at + 1],
            name: data[at + 16..at + 16 + len].to_vec(),
            value: if apart != 0 || size == 0 {
                Vec::new()
            } else {
                data[start..start + size].to_vec()
            },
            apart: (apart != 0).then(|| (apart, size, long(data, at + 12))),
        }
    });
    Ok(list.collect())
}
/// Write a list of entries from `at` on, with the values at the end. The answer says whether
/// there was room. Entries in a block have a hash.
fn write_entries(data: &mut [u8], at: usize, base: usize, list: &[Entry], hashed: bool) -> bool {
    if at + list.iter().map(Entry::takes).sum::<usize>() + 4 > data.len() {
        return false;
    }
    data[at..].fill(0);
    let (mut at, mut end) = (at, data.len());
    for e in list {
        let room = e.value.len().next_multiple_of(4);
        end -= room;
        data[end..end + e.value.len()].copy_from_slice(&e.value);
        let (inode, size, mut hash) = e.apart.unwrap_or((0, e.value.len(), 0));
        if hashed && e.apart.is_none() {
            hash = attribute(&e.name, &data[end..end + room]) as usize;
        }
        data[at] = e.name.len() as u8;
        data[at + 1] = e.index;
        put(data, at + 2, if room == 0 { 0 } else { end - base });
        for (i, value) in [inode, size, hash].into_iter().enumerate() {
            put32(data, at + 4 + 4 * i, value);
        }
        data[at + 16..at + 16 + e.name.len()].copy_from_slice(&e.name);
        at += e.head();
    }
    true
}

/// What a request does to a range of bytes.
pub(in crate::admin) enum Zap {
    Fill(u8),
    Flip(u8),
}

impl Editor<'_> {
    /// Set an attribute, or take it away. The answer says whether something changed.
    pub fn set_attribute(
        &mut self,
        n: usize,
        (index, name): (u8, &[u8]),
        value: Option<&[u8]>,
    ) -> Result<bool> {
        const FULL: &str = "Insufficient space to store extended attribute data";
        self.load()?;
        let mut inode = self.v.inode(n)?;
        if (index, name) == REST && has_rest(&inode) {
            return refuse("this attribute holds the rest of the file");
        }
        // Nothing else can have the name of the rest.
        let rest = (index, name) == REST && value.is_some();
        if rest || name.len() > 255 || value.is_some_and(|v| v.len() > LONGEST_VALUE) {
            return refuse(FULL);
        }
        let head = 128 + extra(&inode)?;
        let roomy = inode.len() > 128 && head + 8 <= inode.len();
        let mut inner = if roomy && long(&inode, head) == ATTRIBUTES {
            read_entries(&inode, head + 4, head + 4)?
        } else {
            Vec::new()
        };
        let at = attribute_block(&inode);
        let mut outer = Vec::new();
        let mut users = 0;
        if at != 0 {
            if at < self.v.disk.first || at >= self.v.disk.blocks {
                return Err(bad());
            }
            let block = self.v.block(at)?;
            if long(&block, 0) != ATTRIBUTES || long(&block, 8) != 1 {
                return refuse(format!("the block {at} with the attributes is damaged"));
            }
            users = long(&block, 4).max(1);
            outer = read_entries(&block, 32, 0)?;
        }
        let same = |e: &Entry| e.index == index && e.name == name;
        let old = [&inner, &outer].into_iter().flatten().find(|e| same(e));
        let old = old.cloned();
        if value.is_none() && old.is_none() {
            return Ok(false);
        }
        let was = self.v.beside(&inode);
        let held = self.v.disk.held(&inode);
        let before = (inner.clone(), outer.clone());
        let place = inner.iter().position(same);
        inner.retain(|e| !same(e));
        outer.retain(|e| !same(e));
        if let Some(value) = value {
            let mut new = Entry {
                index,
                name: name.to_vec(),
                value: value.to_vec(),
                apart: None,
            };
            if !self.fit(&inode, (head, roomy), &mut inner, &mut outer, &new) {
                if !self.v.has_values() || value.is_empty() {
                    return refuse(FULL);
                }
                new.value = Vec::new();
                new.apart = Some((0, value.len(), 0));
                let (kept, others) = (inner.clone(), outer.clone());
                if !self.fit(&inode, (head, roomy), &mut inner, &mut outer, &new) {
                    return refuse(FULL);
                }
                (inner, outer) = (kept, others);
                let sum = crc32c(self.v.disk.seed, value);
                let v = self.hold_value(n, value, sum as usize)?;
                let hash = attribute(name, &sum.to_le_bytes()) as usize;
                new.apart = Some((v, value.len(), hash));
                self.fit(&inode, (head, roomy), &mut inner, &mut outer, &new);
            }
        }
        if let Some(place) = place.filter(|&at| at < inner.len() && same(&inner[inner.len() - 1])) {
            // The new value has the place of the old one.
            let last = inner.len() - 1;
            inner[place..=last].rotate_right(1);
        }
        if roomy && inner != before.0 {
            inode[head..].fill(0);
            if !inner.is_empty() {
                put32(&mut inode, head, ATTRIBUTES);
                write_entries(&mut inode, head + 4, head + 4, &inner, false);
            }
        }
        if outer != before.1 {
            let mut to = at;
            if at != 0 && (users > 1 || outer.is_empty()) {
                // Files with the same attributes share the block.
                if users > 1 {
                    let mut block = self.v.block(at)?;
                    put32(&mut block, 4, users - 1);
                    self.v.stage_attributes(at, block);
                } else {
                    self.give_back(at..at + 1)?;
                }
                to = 0;
            }
            if !outer.is_empty() {
                if to == 0 {
                    self.near(n);
                    to = self.v.fresh(1)?.start;
                }
                let mut block = vec![0; self.v.disk.size];
                put32(&mut block, 0, ATTRIBUTES);
                put32(&mut block, 4, 1);
                put32(&mut block, 8, 1);
                write_entries(&mut block, 32, 0, &outer, true);
                self.v.stage_attributes(to, block);
                let compat = self.v.disk.compat() | ATTRIBUTE_BLOCKS;
                put32(&mut self.v.disk.sb, 92, compat);
            }
            put32(&mut inode, 104, to & 0xffff_ffff);
            put(&mut inode, 118, to >> 32);
        }
        if let Some((v, ..)) = old.and_then(|e| e.apart) {
            for at in self.v.count_value(v, false)? {
                self.give_back(at..at + 1)?;
            }
        }
        let now = self.v.beside(&inode);
        self.v.hold(&mut inode, held.saturating_sub(was) + now);
        self.v.stage_inode(n, inode)?;
        Ok(true)
    }
    /// Add an entry to the ones in the inode, or else to those in the block, where it has room.
    fn fit(
        &self,
        inode: &[u8],
        (head, roomy): (usize, bool),
        inner: &mut Vec<Entry>,
        outer: &mut Vec<Entry>,
        new: &Entry,
    ) -> bool {
        let need = |list: &[Entry]| list.iter().map(Entry::takes).sum::<usize>() + new.takes();
        if roomy && head + 8 + need(inner) <= inode.len() {
            inner.push(new.clone());
        } else if 36 + need(outer) <= self.v.disk.size {
            outer.push(new.clone());
            outer.sort_by(|a, b| {
                let key = |e: &Entry| (e.index, e.name.len());
                key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
            });
        } else {
            return false;
        }
        true
    }
    /// Give a value an inode of its own, near another one.
    fn hold_value(&mut self, near: usize, value: &[u8], sum: usize) -> Result<usize> {
        let n = self.take(near, false)?;
        let mut inode = self.v.new_inode(0o100600, 1, value.len());
        let flags = long(&inode, 32) | HOLDS_VALUE;
        for (at, value) in [(32, flags), (8, sum), (12, 0), (36, 1)] {
            put32(&mut inode, at, value);
        }
        self.v.stage_inode(n, inode)?;
        self.near(n);
        let size = self.v.disk.size;
        let mut data = value.to_vec();
        data.resize(value.len().next_multiple_of(size), 0);
        let parts = self.lay(n, 0..data.len() / size, false, (&[], None))?;
        for part in &parts {
            let first = part.first.unwrap_or(0) * size;
            self.put(part.block, &data[first..first + part.count * size])?;
        }
        self.v.remake(n, &parts, Vec::new(), true)?;
        Ok(n)
    }
    /// Take blocks for a range of a file, where `before` has the parts that end in front of it,
    /// and `next` is the one after it.
    fn lay(
        &mut self,
        n: usize,
        range: Range<usize>,
        unwritten: bool,
        (before, next): (&[Part], Option<&Part>),
    ) -> Result<Vec<Part>> {
        let ratio = self.v.disk.ratio;
        // From here on the blocks are of a cluster that the file has already.
        let shared = next.and_then(|part| Some((part.first? / ratio * ratio, part.block)));
        let extents = has_extents(&self.v.inode(n)?);
        let mut parts: Vec<Part> = before.last().copied().into_iter().collect();
        let mut at = range.start;
        while at < range.end {
            let blocks = match shared {
                Some((from, block)) if at >= from => {
                    let start = self.v.cluster(block) + at - from;
                    start..start + range.end - at
                }
                _ => {
                    let end = shared.map_or(range.end, |(from, _)| range.end.min(from));
                    self.place(parts.last(), at, end - at, extents)?
                }
            };
            parts.push(Part {
                first: Some(at),
                block: blocks.start,
                count: blocks.len(),
                unwritten,
                leads: None,
            });
            at += blocks.len();
        }
        Ok(parts.split_off(before.len().min(1)))
    }
    /// Have blocks be free that nothing leads to any more.
    fn give_back(&mut self, blocks: Range<usize>) -> Result<()> {
        let disk = &self.v.disk;
        let end = blocks.end.min(disk.blocks);
        let mut at = blocks.start.max(disk.first);
        while at < end {
            let g = (at - self.v.disk.first) / self.v.disk.per;
            let stop = end.min(self.v.disk.span(g).end);
            for at in at..stop {
                if self.v.blocks.has(at) {
                    self.v.blocks.release(at);
                }
            }
            self.v.enter(at..stop, false)?;
            self.v.spared.claim(at, stop - at, |_| {});
            at = stop;
        }
        Ok(())
    }
    /// What a file leads to: its data, and what leads to that.
    fn split(&mut self, n: usize) -> Result<(Vec<Part>, Vec<Part>)> {
        let inode = self.v.inode(n)?;
        // This says what is damaged, which the other one leaves out.
        self.v.disk.map(self.v.f, n, &inode)?;
        let parts = self.v.lead(n, &inode)?;
        Ok(parts.into_iter().partition(|part| part.first.is_some()))
    }
    /// Lead a file to other blocks, and give back what is left of those that led to them.
    fn lead_to(&mut self, n: usize, data: &[Part], pool: Vec<Part>) -> Result<()> {
        for left in self.v.remake(n, data, pool, true)? {
            self.v.release(left)?;
        }
        Ok(())
    }
    /// Free the blocks of a file in a range, which becomes a hole.
    pub fn punch(&mut self, n: usize, range: Range<usize>) -> Result<()> {
        self.ordinary(n)?;
        self.load()?;
        let inode = self.v.inode(n)?;
        if is_inline(&inode) {
            if is_directory(&inode) {
                return refuse("the names of this directory lie in its inode");
            }
            if range.start == 0 {
                self.v.edit_inode(n, |inode| empty(inode))?;
            }
            return Ok(());
        }
        let (data, pool) = self.split(n)?;
        let (mut kept, mut gone) = (Vec::new(), Vec::new());
        for part in data {
            let first = part.first.unwrap_or(0);
            let end = first + part.count;
            let (from, to) = (range.start.clamp(first, end), range.end.clamp(first, end));
            let mut keep = |from: usize, to: usize| {
                if from < to {
                    kept.push(Part {
                        first: Some(from),
                        block: part.block + from - first,
                        count: to - from,
                        ..part
                    });
                }
            };
            if from >= to {
                keep(first, end);
                continue;
            }
            keep(first, from);
            keep(to, end);
            gone.push(part.block + from - first..part.block + to - first);
        }
        if gone.is_empty() {
            return Ok(());
        }
        self.lead_to(n, &kept, pool)?;
        // The first and the last cluster of a range can hold blocks that stay.
        let ratio = self.v.disk.ratio;
        let mut stay = BTreeSet::new();
        if ratio > 1 {
            for part in &kept {
                stay.insert(self.v.cluster(part.block));
                stay.insert(self.v.cluster(part.block + part.count - 1));
            }
        }
        let mut done = BTreeSet::new();
        for range in gone {
            let mut start = self.v.cluster(range.start);
            let mut end = self.v.cluster(range.end - 1) + ratio;
            // Two parts that go can have blocks of one cluster, too.
            while start < end && (stay.contains(&start) || done.contains(&start)) {
                start += ratio;
            }
            while start < end && (stay.contains(&(end - ratio)) || done.contains(&(end - ratio))) {
                end -= ratio;
            }
            if start < end {
                done.extend([start, end - ratio]);
                self.give_back(start..end)?;
            }
        }
        Ok(())
    }
    /// Give a file blocks where it has none in a range. Without an end, this goes on as long
    /// as there is room.
    pub fn reserve(&mut self, n: usize, start: usize, end: Option<usize>) -> Result<()> {
        self.ordinary(n)?;
        self.load()?;
        let inode = self.v.inode(n)?;
        if is_inline(&inode) {
            return refuse("No block for an inode with inline data");
        }
        let extents = has_extents(&inode);
        let per = self.v.disk.size / 4;
        let most = self.v.disk.reach(&inode);
        self.near(n);
        let (data, pool) = self.split(n)?;
        let mut parts = Vec::new();
        let (mut at, stop) = (start, end.unwrap_or(most).min(most));
        // Without an end, this many blocks stay for what leads to the new ones.
        let spare = 8 + self.v.room() / if extents { 1024 } else { per };
        let mut left = end.map_or(
            self.v.room().saturating_sub(spare * self.v.disk.ratio),
            |_| usize::MAX,
        );
        let mut new = Vec::new();
        let ends = data.iter().map(|part| {
            let first = part.first.unwrap_or(0);
            (first, first + part.count, Some(*part))
        });
        for (first, next, part) in ends
            .collect::<Vec<_>>()
            .into_iter()
            .chain([(most, most, None)])
        {
            let hole = at..first.min(stop).min(at.saturating_add(left));
            if !hole.is_empty() {
                left -= hole.len();
                let laid = self.lay(n, hole, extents, (&parts, part.as_ref()))?;
                new.extend(laid.iter().copied());
                parts.extend(laid);
            }
            at = at.max(next);
            parts.extend(part);
        }
        if new.is_empty() {
            return match end {
                None if at < stop && left == 0 => {
                    refuse("Could not allocate block in ext2 filesystem")
                }
                _ => Ok(()),
            };
        }
        if !extents {
            // Only extents can say that a block was never written.
            let zeros = vec![0; self.v.disk.size];
            for at in new
                .iter()
                .flat_map(|part| part.block..part.block + part.count)
            {
                self.put(at, &zeros)?;
            }
        }
        self.lead_to(n, &parts, pool)
    }
    /// Have a block of a file be another one, or a hole. The bitmaps stay as they are.
    pub fn lead_block(&mut self, n: usize, logical: usize, block: usize) -> Result<()> {
        self.load()?;
        let inode = self.v.inode(n)?;
        if is_inline(&inode) {
            return refuse("No block for an inode with inline data");
        }
        if block >= self.v.disk.blocks {
            return refuse("Illegal block number");
        }
        if logical >= self.v.disk.reach(&inode) {
            return refuse(TOO_FAR);
        }
        let (data, pool) = self.split(n)?;
        let mut parts = Vec::new();
        for part in data {
            let first = part.first.unwrap_or(0);
            let end = first + part.count;
            let cut = logical.clamp(first, end);
            let after = (logical + 1).clamp(first, end);
            for (from, to) in [(first, cut), (after, end)] {
                if from < to {
                    parts.push(Part {
                        first: Some(from),
                        block: part.block + from - first,
                        count: to - from,
                        ..part
                    });
                }
            }
        }
        if block != 0 {
            let place = parts.partition_point(|part: &Part| part.first < Some(logical));
            let new = Part {
                first: Some(logical),
                block,
                count: 1,
                unwritten: false,
                leads: None,
            };
            parts.insert(place, new);
        }
        self.lead_to(n, &parts, pool)
    }
    /// Give a file one more block, and tell which. It holds zeros.
    pub fn add_block(&mut self, n: usize, logical: usize) -> Result<usize> {
        self.ordinary(n)?;
        self.load()?;
        let inode = self.v.inode(n)?;
        if is_inline(&inode) {
            return refuse("No block for an inode with inline data");
        }
        if logical >= self.v.disk.reach(&inode) {
            return refuse(TOO_FAR);
        }
        let (mut data, pool) = self.split(n)?;
        let has = |part: &&Part| {
            let first = part.first.unwrap_or(0);
            (first..first + part.count).contains(&logical)
        };
        if let Some(part) = data.iter().find(has) {
            return Ok(part.block + logical - part.first.unwrap_or(0));
        }
        self.near(n);
        let place = data.partition_point(|part| part.first < Some(logical));
        let laid = self.lay(
            n,
            logical..logical + 1,
            false,
            (&data[..place], data.get(place)),
        )?;
        let new = *laid.first().ok_or_else(bad)?;
        self.put(new.block, &vec![0; self.v.disk.size])?;
        data.insert(place, new);
        self.lead_to(n, &data, pool)?;
        Ok(new.block)
    }
    /// Give a directory one more block, without entries.
    pub fn expand_directory(&mut self, n: usize) -> Result<()> {
        let inode = self.directory(n)?;
        self.load()?;
        if is_inline(&inode) {
            let page = self.v.inline_page(n)?;
            return self.v.expand(n, &page);
        }
        self.v.add_page(n)
    }
    /// Have the bitmap alone say that blocks are in use, or free. The answer names those of
    /// which it said so already.
    pub fn set_blocks(&mut self, blocks: Range<usize>, used: bool) -> Result<Vec<usize>> {
        let mut same = Vec::new();
        let counted = std::mem::replace(&mut self.v.counted, false);
        let mut at = blocks.start;
        while at < blocks.end {
            let g = (at - self.v.disk.first) / self.v.disk.per;
            let span = self.v.disk.span(g);
            let end = blocks.end.min(span.end);
            let group = self.v.group(g);
            let map = self.v.disk.block_map(self.v.f, g, &group);
            let ratio = self.v.disk.ratio;
            let entered = map.and_then(|map| {
                // Blocks of one cluster are in use together.
                same.extend((at..end).filter(|b| {
                    let i = b - span.start;
                    bit(&map, i / ratio) == used || *b > at && i % ratio != 0
                }));
                self.v.enter(at..end, used)
            });
            if let Err(e) = entered {
                self.v.counted = counted;
                return Err(e);
            }
            at = end;
        }
        self.v.counted = counted;
        self.forget_blocks();
        Ok(same)
    }
    /// The same for inodes.
    pub fn set_inodes(&mut self, inodes: Range<usize>, used: bool) -> Result<Vec<usize>> {
        let mut same = Vec::new();
        for n in inodes {
            if self.v.is_in_use(n)? == used {
                same.push(n);
            } else {
                self.v.flip_inode(n, used)?;
            }
        }
        Ok(same)
    }
    /// The first inode from the group of another one on that nothing uses.
    pub fn free_inode(&mut self, near: usize) -> Result<Option<usize>> {
        let v = &mut self.v;
        let (ipg, start) = (v.disk.ipg, (near - 1) / v.disk.ipg);
        for g in (start..v.count()).chain(0..start) {
            let group = v.group(g);
            let map = v.disk.inode_map(v.f, g, &group)?;
            let first = v.first_inode().saturating_sub(g * ipg + 1);
            let i = super::maps::seek(&map, first, ipg, false);
            if i < ipg {
                return Ok(Some(g * ipg + i + 1));
            }
        }
        Ok(None)
    }
    /// Change the bytes of a block, wherever it is. What the volume keeps there for itself is
    /// written last, so that this stays.
    pub fn zap(&mut self, block: usize, bytes: Range<usize>, how: Zap) -> Result<()> {
        let mut data = self.v.block(block)?;
        for b in data.get_mut(bytes.clone()).ok_or_else(bad)? {
            match how {
                Zap::Fill(with) => *b = with,
                Zap::Flip(with) => *b ^= with,
            }
        }
        self.put_block(block, bytes, &data)
    }
    /// Have a block hold this, where these bytes are new.
    pub fn put_block(&mut self, block: usize, bytes: Range<usize>, data: &[u8]) -> Result<()> {
        let size = self.v.disk.size;
        let own = block == 1024 / size
            || (0..self.v.count()).any(|g| self.v.disk.descriptor_offset(g) / size == block);
        if own {
            self.late
                .push((block * size + bytes.start, data[bytes].to_vec()));
        }
        self.v.stage(block, data.to_vec());
        self.forget_blocks();
        Ok(())
    }
    /// The superblock with all that was asked for.
    pub fn asked_superblock(&self) -> Vec<u8> {
        let mut sb = self.v.disk.sb.clone();
        self.asked.iter().for_each(|(&at, &b)| sb[at] = b);
        sb
    }
    /// Change fields of the superblock that say how the volume is laid out. The session goes on
    /// with it as it was, and this is written last.
    pub fn ask_superblock(&mut self, change: impl FnOnce(&mut [u8]) -> Result<()>) -> Result<()> {
        self.may_change()?;
        let before = self.asked_superblock();
        let mut sb = before.clone();
        change(&mut sb)?;
        // A checksum stays, also when it is the right one.
        let differ = |at: &usize| sb[*at] != before[*at];
        self.asked
            .extend((0..sb.len()).filter(differ).map(|at| (at, sb[at])));
        Ok(())
    }
    /// Show another checksum of the superblock from now on. The right one is written.
    pub fn ask_sum(&mut self, sum: usize) -> Result<()> {
        self.may_change()?;
        let bytes = (sum as u32).to_le_bytes();
        self.asked.extend((1020..1024).zip(bytes));
        Ok(())
    }
    fn asked_table(&self) -> Vec<u8> {
        let mut table = self.v.table.clone();
        self.asked_groups.iter().for_each(|(&at, &b)| table[at] = b);
        table
    }
    /// Change fields of the descriptor of a group, whose checksum stays as it is.
    pub fn ask_group<T>(
        &mut self,
        g: usize,
        change: impl FnOnce(&mut [u8]) -> Result<T>,
    ) -> Result<T> {
        self.may_change()?;
        let (at, len) = (g * self.v.disk.desc, self.v.disk.desc);
        let mut b = self.asked_table()[at..at + len].to_vec();
        let before = b.clone();
        let done = change(&mut b)?;
        for i in (0..len).filter(|&i| b[i] != before[i]) {
            self.asked_groups.insert(at + i, b[i]);
        }
        Ok(done)
    }
    /// Look at the volume with all that was asked for.
    pub fn shown<T>(&mut self, look: impl FnOnce(&Disk, &mut File) -> Result<T>) -> Result<T> {
        if self.asked.is_empty() && self.asked_groups.is_empty() {
            return look(&self.v.disk, self.v.f);
        }
        let (sb, table) = (self.asked_superblock(), self.asked_table());
        let sb = std::mem::replace(&mut self.v.disk.sb, sb);
        let given = self.v.disk.given.replace(table);
        let done = look(&self.v.disk, self.v.f);
        (self.v.disk.sb, self.v.disk.given) = (sb, given);
        done
    }
    /// Write what was asked for, after all else.
    pub(super) fn write_asked(&mut self) -> Result<()> {
        if self.asked.is_empty() && self.asked_groups.is_empty() && self.late.is_empty() {
            return Ok(());
        }
        self.v.is_ours()?;
        let (size, len) = (self.v.disk.size, self.v.disk.desc);
        // The descriptors stay where they are, whatever the superblock says from now on.
        let places: Vec<_> = (0..self.v.count())
            .map(|g| self.v.disk.descriptor_offset(g))
            .collect();
        let kinds = [METADATA_SUMS, GROUP_SUMS];
        let has = |v: &super::volume::Volume| kinds.map(|bit| v.disk.restrict() & bit != 0);
        let before = has(&self.v);
        let mut table = self.v.table.clone();
        if !self.asked.is_empty() {
            self.v.disk.sb = self.asked_superblock();
            self.v.disk.seed = seed_of(&self.v.disk.sb);
        }
        if has(&self.v) != before {
            for (g, d) in table.chunks_exact_mut(len).enumerate() {
                let sum = self.v.disk.group_sum(g, d);
                put(d, 30, sum.unwrap_or(0));
            }
        }
        self.asked_groups.iter().for_each(|(&at, &b)| table[at] = b);
        for (g, at) in places.into_iter().enumerate() {
            let d = &table[g * len..(g + 1) * len];
            if *d != self.v.table[g * len..(g + 1) * len] {
                self.v.keep([at / size..at / size + 1])?;
                write(self.v.f, at, d)?;
            }
        }
        if !self.asked.is_empty() {
            self.v.seal();
            self.v.keep([1024 / size..1024 / size + 1])?;
            write(self.v.f, 1024, &self.v.disk.sb)?;
        }
        for (at, bytes) in std::mem::take(&mut self.late) {
            self.v
                .keep([at / size..(at + bytes.len()).div_ceil(size)])?;
            write(self.v.f, at, &bytes)?;
        }
        settle(self.v.f)
    }
    /// Write an inode with the checksum that it has here, which stays until it is changed again.
    pub fn keep_inode_sum(&mut self, n: usize, inode: Vec<u8>) -> Result<()> {
        self.v.disk.odd.insert(n);
        let (block, at) = self.v.inode_place(n);
        let mut data = self.v.block(block)?;
        data[at..at + inode.len()].copy_from_slice(&inode);
        self.v.stage(block, data);
        Ok(())
    }
    /// The limits and the use of the users, the groups, or the projects.
    pub fn quota(&mut self, kind: usize) -> Result<Vec<(usize, [usize; 6])>> {
        let Some(n) = self.v.quota_file(kind) else {
            return refuse("Filesystem has no such quota");
        };
        self.v.quota_records(kind, n)
    }
    /// The inodes that the file of orphans lists.
    pub fn listed_orphans(&mut self) -> Result<Vec<usize>> {
        let Some(n) = self.v.orphan_file() else {
            return Ok(Vec::new());
        };
        self.v.all_orphans(n)
    }
}
