//! The files that count what each user, group, and project has. Their layout is from
//! files that Debian 13's mke2fs and e2fsck made.
//!
//! A file has pieces of 1 KiB. The first is a header, and the second is the root of a
//! tree by the four bytes of a number, highest first, whose last pieces name those with
//! the records.
use super::grow::Grown;
use super::*;
use std::collections::BTreeMap;

const PIECE: usize = 1024;
/// Bytes of a record, and the records of a piece after its head.
const RECORD: usize = 72;
const RECORDS: usize = (PIECE - 16) / RECORD;
/// The inodes of the files, their marks, and where the superblock names them.
const FILES: [(usize, u32, usize); 3] = [
    (3, 0xd9c0_1f11, 0x240),
    (4, 0xd9c0_1927, 0x244),
    (PROJECTS, 0xd9c0_3f14, 0x26c),
];
const PROJECTS: usize = 12;
/// What a program must not change.
const IMMUTABLE: usize = 0x10;

/// The pieces of a file, for how many inodes and bytes each number has.
fn pieces(mark: u32, usage: &BTreeMap<usize, (usize, usize)>) -> Vec<Vec<u8>> {
    let mut all = vec![vec![0; PIECE]; 2];
    let mut open = 0;
    for (&number, &(inodes, bytes)) in usage {
        let mut at = 1;
        for shift in [24, 16, 8, 0] {
            let slot = (number >> shift & 255) * 4;
            let mut next = long(&all[at], slot);
            if shift == 0 && open != 0 {
                next = open;
            } else if next == 0 {
                next = all.len();
                all.push(vec![0; PIECE]);
            }
            put32(&mut all[at], slot, next);
            at = next;
        }
        let leaf = &mut all[at];
        let count = word(leaf, 8);
        put(leaf, 8, count + 1);
        let record = &mut leaf[16 + count * RECORD..][..RECORD];
        put32(record, 0, number);
        put32(record, 24, inodes);
        put32(record, 48, bytes);
        put32(record, 52, bytes >> 32);
        open = if count + 1 < RECORDS { at } else { 0 };
    }
    let week = 7 * 86400;
    let words = [mark as usize, 1, week, week, 0, all.len(), 0, open];
    for (i, value) in words.into_iter().enumerate() {
        put32(&mut all[0], i * 4, value);
    }
    all
}

impl Plan<'_> {
    pub(super) fn counts(&self, kind: usize) -> bool {
        self.opt.restrict & QUOTA != 0 && self.opt.quotas[kind]
    }
    /// Where the superblock names these files.
    pub(super) fn quota_files(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let files = FILES.iter().enumerate();
        files
            .filter(|(kind, _)| self.counts(*kind))
            .map(|(_, &(number, _, at))| (at, number))
    }
    /// Make the files, or make them again for more files than were there.
    pub(super) fn make_quotas(&mut self) -> Result<()> {
        for (kind, (number, mark, _)) in FILES.into_iter().enumerate() {
            if !self.counts(kind) {
                continue;
            }
            // Those of the file system itself do not count.
            let mut usage = BTreeMap::new();
            for inode in &self.inodes {
                let own = inode.number != ROOT && inode.number < LOST_FOUND
                    || inode.number > LOST_FOUND && inode.number <= self.first_inodes();
                if own {
                    continue;
                }
                let b = &inode.bytes;
                let owner = match kind {
                    0 => word(b, 2) | word(b, 120) << 16,
                    1 => word(b, 24) | word(b, 122) << 16,
                    _ => 0,
                };
                let blocks = long(b, 28) | word(b, 116) << 32;
                let (inodes, bytes) = usage.entry(owner).or_insert((0, 0));
                *inodes += 1;
                *bytes += blocks * 512;
            }
            self.make_quota(kind, number, &pieces(mark, &usage))?;
        }
        Ok(())
    }
    fn make_quota(&mut self, kind: usize, number: usize, pieces: &[Vec<u8>]) -> Result<()> {
        let full = || no_room("the quota files");
        let size = self.opt.size;
        let (mut places, was_mapped) = std::mem::take(&mut self.quotas[kind]);
        if was_mapped {
            return Err(no_room("the quota files, which are in too many pieces"));
        }
        self.contents.retain(|(at, _)| !places.contains(&Some(*at)));
        self.inodes.retain(|inode| inode.number != number);
        // The root of the tree is written after the first record.
        let order = [0, 2, 3, 4, 5, 1].into_iter().chain(6..pieces.len());
        places.resize((pieces.len() * PIECE).div_ceil(size), None);
        for i in order {
            let place = &mut places[i * PIECE / size];
            if place.is_none() {
                *place = Some(self.space.take_run(0, 1).ok_or_else(full)?.start);
            }
        }
        let mut map = Grown::new(self.has_extents(), size, 0);
        let bytes = pieces.concat();
        for (i, (place, part)) in places.iter().zip(bytes.chunks(size)).enumerate() {
            let at = place.ok_or_else(full)?;
            map.list(&mut self.space, i, at).ok_or_else(full)?;
            let mut block = part.to_vec();
            block.resize(size, 0);
            self.contents.push((at, block));
        }
        let blocks = map.count();
        let (body, index) = map.finish(self.opt.sums().then(|| self.seed(number)));
        let map = Map {
            blocks: vec![0; blocks - index.len()],
            index,
            body,
        };
        let mut inode = self.make_inode(0o100600, 1, bytes.len(), &map);
        let flags = long(&inode, 32);
        put32(&mut inode, 32, flags | IMMUTABLE);
        self.quotas[kind] = (places, !map.index.is_empty());
        self.contents.extend(map.index);
        self.keep_inode(number, inode);
        Ok(())
    }
}

#[test]
fn every_owner_is_found_by_its_number() {
    // More than one piece has records of, and far apart.
    let owners = (0..40).map(|i| (i * i * 70_001, (i + 1, i << 30)));
    let usage: BTreeMap<_, _> = owners.collect();
    let all = pieces(1, &usage);
    assert_eq!(long(&all[0], 20), all.len());
    for (&number, &(inodes, bytes)) in &usage {
        let place = [24, 16, 8, 0]
            .iter()
            .fold(1, |at, shift| long(&all[at], (number >> shift & 255) * 4));
        let leaf = &all[place];
        let records = leaf[16..].chunks_exact(RECORD).take(word(leaf, 8));
        let mut found = records.filter(|record| long(record, 0) == number);
        let record = found.next().unwrap();
        assert_eq!(long(record, 24), inodes);
        assert_eq!(long(record, 48) | long(record, 52) << 32, bytes);
        assert!(found.next().is_none());
    }
}
