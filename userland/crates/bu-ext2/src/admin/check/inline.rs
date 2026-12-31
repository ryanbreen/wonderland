//! Files, directories, and links whose data lies in the inode itself: see "Inline Data" in the
//! kernel.org ext4 documentation. The first 60 bytes take the place of the pointers, and what is
//! left is the value of an attribute, which is there even if nothing is left. In a directory the
//! number of the one above it comes first, and the entries behind it and those in the attribute
//! are two lists, each of which fills its place.
//!
//! The entries of such a directory are read and written as one block, with "." and ".." before
//! them, that has the number `APART` and that of the inode.
use super::super::files::{extra, has_extents, is_directory, is_inline, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::folders::{entry, TAIL, TAIL_KIND};
use super::inodes::{kind, EXTENT_MAP};
use super::volume::Volume;
use super::Problem;
use std::ops::Range;

/// Blocks from this number on stand for the entries in an inode.
pub(super) const APART: usize = 1 << 60;
/// How much of the data takes the place of the pointers.
pub(super) const SMALL: usize = 60;
/// Where the entries in the attribute begin in the block that is made of both lists.
pub(super) const REST: usize = 80;
/// The name of the attribute, and the number of what stands before it.
const NAME: (u8, &[u8]) = (7, b"data");

/// Where the attributes of an inode begin, if it has any or room for them.
fn attributes(inode: &[u8]) -> Option<usize> {
    let at = 128 + extra(inode).ok()?;
    (inode.len() > 128 && at + 8 <= inode.len() && at % 4 == 0).then_some(at)
}
/// The entry of the attribute with the rest of the data, and where that lies.
fn rest(inode: &[u8]) -> Option<(usize, Range<usize>)> {
    let first = attributes(inode)? + 4;
    if long(inode, first - 4) != ATTRIBUTES {
        return None;
    }
    let mut at = first;
    loop {
        let head = inode.get(at..at + 16).filter(|e| long(e, 0) != 0)?;
        let len = usize::from(head[0]);
        if head[1] == NAME.0 && inode.get(at + 16..at + 16 + len)? == NAME.1 {
            let (start, size) = (first + word(head, 2), long(head, 8));
            let value = if size == 0 { 0..0 } else { start..start + size };
            return (long(head, 4) == 0 && size <= inode.len() && value.end <= inode.len())
                .then_some((at, value));
        }
        at += (16 + len).next_multiple_of(4);
    }
}
/// The inode without the flag.
fn bare(inode: &[u8]) -> Vec<u8> {
    let mut inode = inode.to_vec();
    let flags = long(&inode, 32) & !INLINE;
    put32(&mut inode, 32, flags);
    inode
}
/// Whether an inode has the attribute that only data in it can need.
pub(super) fn has_rest(inode: &[u8]) -> bool {
    rest(inode).is_some()
}
/// Add the attribute without a value. The answer says whether there was room.
pub(super) fn add_rest(inode: &mut [u8]) -> bool {
    let Some(head) = attributes(inode) else {
        return false;
    };
    let need = 16 + NAME.1.len();
    let mut at = head + 4;
    let mut least = inode.len();
    if long(inode, head) != ATTRIBUTES {
        inode[head..].fill(0);
    } else {
        while let Some(found) = inode.get(at..at + 16).filter(|e| long(e, 0) != 0) {
            if long(found, 4) == 0 && long(found, 8) != 0 {
                least = least.min(head + 4 + word(found, 2));
            }
            at += (16 + usize::from(found[0])).next_multiple_of(4);
        }
    }
    if at + need + 4 > least {
        return false;
    }
    put32(inode, head, ATTRIBUTES);
    inode[at] = NAME.1.len() as u8;
    inode[at + 1] = NAME.0;
    inode[at + 16..at + need].copy_from_slice(NAME.1);
    true
}
/// Give the attribute its name again, where a part of that is damaged.
fn name_rest(inode: &mut [u8]) -> bool {
    let Some(mut at) = attributes(inode).filter(|&at| long(inode, at) == ATTRIBUTES) else {
        return false;
    };
    at += 4;
    while let Some(found) = inode.get(at..at + 20).filter(|e| long(e, 0) != 0) {
        let len = usize::from(found[0]);
        if len == NAME.1.len() && (found[1] == NAME.0 || found[16..] == *NAME.1) {
            inode[at + 1] = NAME.0;
            inode[at + 16..at + 20].copy_from_slice(NAME.1);
            return has_rest(inode);
        }
        at += (16 + len).next_multiple_of(4);
    }
    false
}
/// Have a file that lies in its inode hold nothing.
pub(super) fn empty(inode: &mut [u8]) {
    drop_rest(inode);
    inode[40..100].fill(0);
    put32(inode, 4, 0);
    put32(inode, 108, 0);
    add_rest(inode);
}
/// Take the attribute away.
fn drop_rest(inode: &mut [u8]) {
    let Some((at, value)) = rest(inode) else {
        return;
    };
    let next = at + 16 + NAME.1.len();
    let mut end = next;
    while let Some(found) = inode.get(end..end + 16).filter(|e| long(e, 0) != 0) {
        end += (16 + usize::from(found[0])).next_multiple_of(4);
    }
    inode[value].fill(0);
    inode.copy_within(next..end, at);
    inode[at + end - next..end].fill(0);
    if let Some(head) = attributes(inode).filter(|&head| long(inode, head + 4) == 0) {
        inode[head..].fill(0);
    }
}
/// An entry with the room that it needs, and nothing behind that.
fn packed(b: &[u8]) -> Vec<Vec<u8>> {
    let (mut all, mut at) = (Vec::new(), 0);
    while let Some((n, length, len)) = entry(b, at) {
        if n != 0 {
            all.push(b[at..at + (8 + len).next_multiple_of(4)].to_vec());
        }
        at += length;
    }
    all
}
/// Fill a place with entries, of which the last one has the room that is left. What has no room
/// is the answer.
fn fill<'a>(b: &mut [u8], mut entries: &'a [Vec<u8>]) -> &'a [Vec<u8>] {
    b.fill(0);
    let (mut at, mut last) = (0, 0);
    while let Some((first, others)) = entries.split_first() {
        if at + first.len() > b.len() {
            break;
        }
        b[at..at + first.len()].copy_from_slice(first);
        put(b, at + 4, first.len());
        (last, at, entries) = (at, at + first.len(), others);
    }
    if b.len() >= 8 {
        put(b, last + 4, b.len() - last & 0xffff);
    }
    entries
}

impl Volume<'_> {
    pub fn has_inline(&self) -> bool {
        self.disk.incompat() & INLINE_DATA != 0
    }
    /// The entries of a directory in its inode as one block.
    pub fn inline_page(&mut self, n: usize) -> Result<Vec<u8>> {
        let inode = self.inode(n)?;
        if !is_inline(&inode) {
            // It has a block by now.
            let first = self.data_blocks(&inode, n)?;
            return self.block(*first.first().ok_or_else(bad)?);
        }
        let value = rest(&inode).map_or(0..0, |(_, value)| value);
        let mut b = vec![0; REST + value.len() / 4 * 4];
        let kind = if self.disk.incompat() & FILETYPE != 0 {
            2
        } else {
            0
        };
        for (at, n, name) in [(0, n, &b"."[..]), (12, long(&inode, 40), b"..")] {
            put32(&mut b, at, n);
            put(&mut b, at + 4, 12);
            b[at + 6] = name.len() as u8;
            b[at + 7] = kind;
            b[at + 8..at + 8 + name.len()].copy_from_slice(name);
        }
        b[24..REST].copy_from_slice(&inode[44..100]);
        let len = b.len() - REST;
        b[REST..].copy_from_slice(&inode[value.start..value.start + len]);
        Ok(b)
    }
    /// Write such a block back into the inode. A directory that has no room there any more gets
    /// a block.
    pub fn stage_inline(&mut self, n: usize, mut b: Vec<u8>) -> Result<()> {
        let mut inode = self.inode(n)?;
        if !is_inline(&inode) {
            let first = self.data_blocks(&inode, n)?;
            let first = *first.first().ok_or_else(bad)?;
            return self.stage_names(n, &inode, first, &b);
        }
        let above = long(&b, 12);
        if let Some((_, length, _)) = entry(&b, 12).filter(|&(_, length, _)| length > 12) {
            // The one after it was taken out, and its room has no place there.
            put32(&mut b, 24, 0);
            put(&mut b, 28, length - 12);
        }
        let mut at = 24;
        while at < REST {
            at += entry(&b, at).ok_or_else(bad)?.1;
        }
        if at != REST {
            // An entry lies in both places.
            let entries = packed(&b[24..]);
            let (small, more) = b[24..].split_at_mut(REST - 24);
            let left = fill(small, &entries);
            if !fill(more, left).is_empty() {
                let mut all = vec![0; self.disk.size];
                all[..24].copy_from_slice(&b[..24]);
                fill(&mut all[24..], &entries);
                return self.expand(n, &all);
            }
        }
        put32(&mut inode, 40, above);
        inode[44..100].copy_from_slice(&b[24..REST]);
        if let Some((_, value)) = rest(&inode) {
            inode[value.start..value.start + b.len() - REST].copy_from_slice(&b[REST..]);
        }
        self.stage_inode(n, inode)
    }
    /// Fill a block with the entries of another one.
    fn stage_names(&mut self, n: usize, inode: &[u8], at: usize, b: &[u8]) -> Result<()> {
        let mut new = vec![0; self.disk.size];
        let end = new.len() - if self.disk.has_sums() { TAIL } else { 0 };
        if self.disk.has_sums() {
            put32(&mut new, end + 4, TAIL_KIND);
        }
        let mut entries = packed(&b[24..]);
        entries.insert(0, b[..24].to_vec());
        // The first one stands for two.
        if !fill(&mut new[..end], &entries).is_empty() {
            return Err(bad());
        }
        let length = if entries.len() == 1 { end - 12 } else { 12 };
        put(&mut new, 4, 12);
        put(&mut new, 16, length & 0xffff);
        let seed = self.seed(n, inode);
        self.stage_page(at, new, seed)
    }
    /// Give a directory whose entries lie in its inode a block with these.
    pub fn expand(&mut self, n: usize, b: &[u8]) -> Result<()> {
        self.near = self.disk.span((n - 1) / self.disk.ipg).start;
        let at = self.fresh(1)?.start;
        let mut inode = self.inode(n)?;
        drop_rest(&mut inode);
        let new = self.new_folder(at, 0);
        inode[40..100].copy_from_slice(&new[40..100]);
        let flags = long(&inode, 32) & !INLINE | long(&new, 32) & EXTENT_MAP;
        put32(&mut inode, 32, flags);
        put32(&mut inode, 4, self.disk.size);
        put32(&mut inode, 108, 0);
        let held = self.disk.held(&inode) + self.disk.ratio;
        self.hold(&mut inode, held);
        self.stage_inode(n, inode.clone())?;
        self.stage_names(n, &inode, at, b)
    }
    /// Check whether the data of an inode lies in it. The flag, the attribute, and what is in
    /// the place of the pointers show that, and where one of them says something else than the
    /// others it is made to fit.
    pub fn check_inline(&mut self, n: usize, inode: &mut [u8]) -> Result<()> {
        let flags = long(inode, 32);
        let said = flags & INLINE != 0;
        let more = has_rest(inode);
        if !said && !more || !matches!(kind(inode), 1 | 2 | 7) {
            return Ok(());
        }
        let tree = word(inode, 40) == 0xf30a;
        if tree {
            // The blocks of the file count, and the flag goes.
            return Ok(());
        }
        if !said {
            // The inode of a file with blocks has no such attribute.
            if self.disk.fast_link(inode).is_some() || !self.is_bare(inode) {
                return Ok(());
            }
            let text = format!("Inode {n} has inline data, but not the flag for that.");
            if self.ask(Problem::new(text).line())? {
                put32(inode, 32, flags & !EXTENT_MAP | INLINE);
            }
        } else if has_extents(inode) {
            let text = format!("Inode {n} seems to have inline data but extent flag is set.");
            if self.ask(Problem::new(text).line())? {
                put32(inode, 32, flags & !EXTENT_MAP);
            }
        }
        if !self.has_inline() {
            if !more {
                return Ok(());
            }
            let text =
                format!("Inode {n} has inline data, but superblock is missing INLINE_DATA feature");
            if self.ask(Problem::new(text).line())? {
                let incompat = self.disk.incompat() | INLINE_DATA;
                put32(&mut self.disk.sb, 96, incompat);
            }
        }
        if more {
            return Ok(());
        }
        if kind(inode) == 7 && self.is_link(&bare(inode), true)? {
            // A target that is this short never needs the flag.
            let text = format!("Fast symlink {n} has the inline data flag set.");
            if self.ask(Problem::new(text).verb("Clear flag", "CLEARED").stop())? {
                put32(inode, 32, long(inode, 32) & !INLINE);
            }
            return Ok(());
        }
        let text = format!("Inode {n} has INLINE_DATA_FL flag but extended attribute not found.");
        let mut new = inode.to_vec();
        let named = name_rest(&mut new);
        if named || add_rest(&mut new) {
            // What lies in the place of the pointers is there.
            let size = match is_directory(&new) {
                _ if named => long(&new, 4),
                true => SMALL,
                false => long(&new, 4).min(SMALL),
            };
            put32(&mut new, 4, size);
            put32(&mut new, 108, 0);
        } else {
            new[40..100].fill(0);
            let mut flags = long(&new, 32) & !INLINE;
            if self.disk.incompat() & EXTENTS != 0 {
                flags |= EXTENT_MAP;
                put(&mut new, 40, 0xf30a);
                put(&mut new, 44, 4);
            }
            put32(&mut new, 32, flags);
            put32(&mut new, 4, 0);
            put32(&mut new, 108, 0);
        }
        let stays = is_inline(&new);
        let problem = Problem::new(text).stop();
        let yes = self.ask(if stays {
            problem
        } else {
            problem.verb("Truncate", "TRUNCATED")
        })?;
        if yes || self.looks() {
            inode.copy_from_slice(&new);
        }
        Ok(())
    }
    /// Ask about the size of an inode with its own data. The attribute can have more room than
    /// a file needs, and a directory has all of it. A file that is longer than its data ends
    /// with zeros, as one does whose last blocks are holes.
    pub fn inline_size(&mut self, n: usize, inode: &mut [u8]) -> Result<()> {
        let most = SMALL + rest(inode).map_or(0, |(_, value)| value.len());
        let said = long(inode, 4) | long(inode, 108) << 32;
        let is_file = kind(inode) == 1;
        if said > most && !is_file || is_directory(inode) && said != most {
            let text = format!("Inode {n}, i_size is {said}, should be {most}.");
            if self.ask(Problem::new(text))? {
                put32(inode, 4, most);
                put32(inode, 108, 0);
            }
        }
        Ok(())
    }
}

#[test]
fn entries_go_into_the_room_that_there_is() {
    let one = |n: usize, name: &[u8]| {
        let mut b = vec![0; (8 + name.len()).next_multiple_of(4)];
        put32(&mut b, 0, n);
        b[6] = name.len() as u8;
        b[8..8 + name.len()].copy_from_slice(name);
        b
    };
    let entries = [one(12, b"a"), one(13, b"abcde"), one(14, b"b")];
    let mut b = [0; 56];
    assert!(fill(&mut b, &entries).is_empty());
    assert_eq!(packed(&b).len(), 3);
    assert_eq!(entry(&b, 28), Some((14, 28, 1)));
    let mut b = [0; 30];
    assert_eq!(fill(&mut b[..28], &entries).len(), 1);
    // A place without entries has one that is of no inode.
    assert_eq!(fill(&mut b[..28], &[]).len(), 0);
    assert_eq!(entry(&b[..28], 0), Some((0, 28, 0)));
}
#[test]
fn the_attribute_for_the_rest_comes_and_goes() {
    let mut inode = vec![0; 256];
    put(&mut inode, 128, 32);
    assert!(add_rest(&mut inode) && has_rest(&inode));
    let with = inode.clone();
    drop_rest(&mut inode);
    assert!(!has_rest(&inode) && inode[160..].iter().all(|&b| b == 0));
    // Another one stays.
    let mut inode = with;
    put(&mut inode, 184, 0x0101);
    put(&mut inode, 186, 80);
    put32(&mut inode, 192, 4);
    inode[200] = b'a';
    inode[244..248].copy_from_slice(b"mine");
    drop_rest(&mut inode);
    assert!(!has_rest(&inode) && inode[164] == 1 && inode[180] == b'a');
    assert_eq!(&inode[244..248], b"mine");
    assert!(add_rest(&mut inode) && has_rest(&inode));
}
