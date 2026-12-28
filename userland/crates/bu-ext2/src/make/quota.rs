//! The files that count what each user, group, and project has. Their layout is from
//! files that Debian 13's mke2fs and e2fsck made.
//!
//! A file has pieces of 1 KiB. The first is a header, and the second is the root of a
//! tree by the four bytes of a number, highest first, whose last pieces name those with
//! the records.
use super::grow::Grown;
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const PIECE: usize = 1024;
/// Bytes of a record, and the records of a piece after its head.
const RECORD: usize = 72;
const RECORDS: usize = (PIECE - 16) / RECORD;
/// The inodes of the files, their marks, and where the superblock names them.
pub(crate) const FILES: [(usize, u32, usize); 3] = [
    (3, 0xd9c0_1f11, 0x240),
    (4, 0xd9c0_1927, 0x244),
    (PROJECTS, 0xd9c0_3f14, 0x26c),
];
const PROJECTS: usize = 12;
/// What a program must not change.
pub(crate) const IMMUTABLE: usize = 0x10;
/// How many inodes and bytes a number has, by the numbers.
pub(crate) type Usage = BTreeMap<usize, (usize, usize)>;
/// What a file has besides that: the limits of each number, as they are stored, and
/// three words of the header with the time that a limit can be passed for.
pub(crate) struct Limits {
    pub words: [usize; 3],
    pub records: BTreeMap<usize, Vec<u8>>,
}
impl Default for Limits {
    fn default() -> Self {
        let week = 7 * 86400;
        Self {
            words: [week, week, 0],
            records: BTreeMap::new(),
        }
    }
}
/// The inodes and bytes that a record counts.
pub(crate) fn counted(record: &[u8]) -> (usize, usize) {
    (long(record, 24), long(record, 48) | long(record, 52) << 32)
}
/// Read a file with this mark, unless it is damaged. The numbers are in the order in
/// which the file has them.
pub(crate) fn read_file(file: &[u8], mark: u32) -> Option<(Vec<usize>, Limits)> {
    let piece = |n: usize| file.get(n.checked_mul(PIECE)?..(n + 1).checked_mul(PIECE)?);
    let head = piece(0)?;
    if long(head, 0) != mark as usize || long(head, 4) != 1 {
        return None;
    }
    let mut level = vec![1];
    for _ in 0..4 {
        let mut below = Vec::new();
        let mut seen = BTreeSet::new();
        for n in level {
            for entry in piece(n)?.chunks_exact(4).map(|entry| long(entry, 0)) {
                if entry != 0 && seen.insert(entry) {
                    piece(entry)?;
                    below.push(entry);
                }
            }
        }
        level = below;
    }
    let mut order = Vec::new();
    let mut limits = Limits {
        words: [8, 12, 16].map(|at| long(head, at)),
        ..Limits::default()
    };
    for n in level {
        for record in piece(n)?[16..].chunks_exact(RECORD) {
            let number = long(record, 0);
            if record.iter().any(|&b| b != 0) && !limits.records.contains_key(&number) {
                order.push(number);
                limits.records.insert(number, record.to_vec());
            }
        }
    }
    Some((order, limits))
}

/// The pieces of a file.
pub(crate) fn pieces(mark: u32, usage: &Usage, limits: &Limits) -> Vec<Vec<u8>> {
    let mut all = vec![vec![0; PIECE]; 2];
    let mut open = 0;
    // Who has nothing now can still have a limit.
    let limited = |record: &&Vec<u8>| {
        let bare = (0..RECORD).filter(|at| !matches!(at, 0..4 | 24..32 | 48..56));
        bare.into_iter().any(|at| record[at] != 0)
    };
    let mut usage = usage.clone();
    for (&number, _) in limits.records.iter().filter(|(_, record)| limited(record)) {
        usage.entry(number).or_insert((0, 0));
    }
    for (&number, &(inodes, bytes)) in &usage {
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
        if let Some(old) = limits.records.get(&number) {
            record.copy_from_slice(old);
        }
        put32(record, 0, number);
        put32(record, 24, inodes);
        put32(record, 28, 0);
        put32(record, 48, bytes);
        put32(record, 52, bytes >> 32);
        open = if count + 1 < RECORDS { at } else { 0 };
    }
    let [blocks, inodes, flags] = limits.words;
    let words = [mark as usize, 1, blocks, inodes, flags, all.len(), 0, open];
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
            let mut usage = Usage::new();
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
                let (inodes, bytes) = usage.entry(owner).or_insert((0, 0));
                *inodes += 1;
                *bytes += sectors(b) * 512;
            }
            self.make_quota(kind, number, &pieces(mark, &usage, &Limits::default()))?;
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
    let usage: Usage = owners.collect();
    let all = pieces(1, &usage, &Limits::default());
    assert_eq!(long(&all[0], 20), all.len());
    let (order, mut limits) = read_file(&all.concat(), 1).unwrap();
    assert!(order.iter().eq(usage.keys()));
    // One with a limit stays when it has nothing, and one without goes.
    limits.records.get_mut(&70_001).unwrap()[40] = 9;
    let rest = pieces(1, &Usage::new(), &limits).concat();
    let (order, limits) = read_file(&rest, 1).unwrap();
    assert_eq!(order, [70_001]);
    assert_eq!(limits.records[&70_001][40], 9);
    assert_eq!(counted(&limits.records[&70_001]), (0, 0));
    assert!(read_file(&rest[..rest.len() - 1], 1).is_none());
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
