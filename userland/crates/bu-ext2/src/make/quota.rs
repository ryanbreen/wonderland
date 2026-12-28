//! The files that count what each user, group, and project has. Their layout is from
//! files that Debian 13's mke2fs and e2fsck made.
//!
//! A file has pieces of 1 KiB. The first is a header, and the second is the root of a
//! tree by the four bytes of a number, highest first, whose last pieces name those with
//! the records.
use super::grow::Grown;
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const PIECE: usize = 1024;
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
/// What could be read of a file.
#[derive(Default)]
pub(crate) struct Found {
    /// The numbers in the order in which the file has them.
    pub order: Vec<usize>,
    pub limits: Limits,
    /// Something is not as it should be, and limits can be missing.
    pub damaged: bool,
}
/// Read a file with this mark, whose pieces `piece` gives as far as there are any. What is
/// damaged is left out, and costs nothing else.
pub(crate) fn read_file<'a>(piece: impl Fn(usize) -> Option<&'a [u8]>, mark: u32) -> Found {
    let mut found = Found::default();
    let head = piece(0).unwrap_or(&[0; PIECE]);
    if long(head, 0) == mark as usize && long(head, 4) == 1 {
        found.limits.words = [8, 12, 16].map(|at| long(head, at));
    } else {
        found.damaged = true;
        if FILES.iter().any(|&(_, known, _)| long(head, 0) == known as usize) {
            // It is a file of another kind, or of a version with other records.
            return found;
        }
    }
    let mut level = vec![1];
    // To how many numbers the tree leads.
    let mut named = 0;
    for last in [false, false, false, true] {
        let mut below = Vec::new();
        let mut seen = BTreeSet::new();
        for n in level {
            let Some(list) = piece(n) else {
                found.damaged = true;
                continue;
            };
            for entry in list.chunks_exact(4).map(|entry| long(entry, 0)) {
                if entry == 0 {
                    continue;
                }
                named += usize::from(last);
                if seen.insert(entry) {
                    below.push(entry);
                } else if !last {
                    // Only a piece with records has more than one way to it.
                    found.damaged = true;
                }
            }
        }
        level = below;
    }
    let place = |number: usize| {
        let mut shifts = [24, 16, 8, 0].into_iter();
        shifts.try_fold(1, |at, shift| Some(long(piece(at)?, (number >> shift & 255) * 4)))
    };
    let mut right = 0;
    for n in level {
        let Some(piece) = piece(n) else {
            found.damaged = true;
            continue;
        };
        let records = piece[16..].chunks_exact(RECORD);
        let records = records.filter(|record| record.iter().any(|&b| b != 0));
        let records: Vec<_> = records
            .map(|record| (long(record, 0), record))
            .map(|(number, record)| (number, record, place(number) == Some(n)))
            .collect();
        let known = records.iter().filter(|record| record.2).count();
        right += known;
        found.damaged |= known != records.len();
        if known == 0 {
            // It holds something else.
            continue;
        }
        for (number, record, known) in records {
            let new = !found.limits.records.contains_key(&number);
            if new {
                found.order.push(number);
            }
            if new || known {
                found.limits.records.insert(number, record.to_vec());
            }
        }
    }
    found.damaged |= right != named;
    found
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

#[cfg(test)]
fn read(all: &[Vec<u8>]) -> Found {
    read_file(|n| all.get(n).map(|piece| &piece[..]), 1)
}
#[test]
fn every_owner_is_found_by_its_number() {
    // More than one piece has records of, and far apart.
    let owners = (0..40).map(|i| (i * i * 70_001, (i + 1, i << 30)));
    let usage: Usage = owners.collect();
    let all = pieces(1, &usage, &Limits::default());
    assert_eq!(long(&all[0], 20), all.len());
    let Found { order, mut limits, damaged } = read(&all);
    assert!(order.iter().eq(usage.keys()) && !damaged);
    // One with a limit stays when it has nothing, and one without goes.
    limits.records.get_mut(&70_001).unwrap()[40] = 9;
    let rest = read(&pieces(1, &Usage::new(), &limits));
    assert_eq!((&rest.order[..], rest.damaged), (&[70_001][..], false));
    assert_eq!(rest.limits.records[&70_001][40], 9);
    assert_eq!(counted(&rest.limits.records[&70_001]), (0, 0));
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

#[test]
fn one_bad_place_costs_no_other_limits() {
    // Three pieces with records, of which the first two hang on one piece of the tree.
    let usage: Usage = (0..40).map(|i| (1000 + i * 10, (1, 0))).collect();
    let mut limits = Limits::default();
    for &number in usage.keys() {
        let mut record = vec![0; RECORD];
        put32(&mut record, 0, number);
        record[40] = 9;
        limits.records.insert(number, record);
    }
    limits.words[0] = 77;
    let all = pieces(1, &usage, &limits);
    let kept = |all: &[Vec<u8>]| {
        let found = read(all);
        let good = |record: &Vec<u8>| record[40] == 9;
        assert!(found.damaged && found.limits.records.values().all(good));
        assert!(found.limits.records.keys().all(|number| usage.contains_key(number)));
        (found.limits.records.len(), found.limits.words[0])
    };
    let lowest = (2..all.len()).find(|&n| word(&all[n], 8) != 0).unwrap() - 1;
    let first = 1000 % 256 * 4;
    // Whoever has a record beside others keeps it when only the way to it is lost.
    for wrong in [0, 1, 5_000_000, usize::MAX >> 32] {
        let mut bad = all.clone();
        put32(&mut bad[lowest], first, wrong);
        assert_eq!(kept(&bad), (40, 77), "{wrong}");
    }
    // A piece with records of nobody.
    let mut bad = all.clone();
    bad[lowest + 1] = vec![0xa5; PIECE];
    assert_eq!(kept(&bad), (40 - RECORDS, 77));
    // The header alone, and one of another kind.
    bad = all.clone();
    bad[0].fill(0);
    assert_eq!(kept(&bad), (40, 7 * 86400));
    put32(&mut bad[0], 0, FILES[1].1 as usize);
    assert_eq!(kept(&bad).0, 0);
    // Two ways to one piece of the tree, which hide that another one is lost.
    let third = long(&all[1], 0);
    let second = long(&all[third], 0);
    bad = all.clone();
    let (a, b) = (long(&all[second], 3 * 4), 4 * 4);
    put32(&mut bad[second], b, a);
    assert!(kept(&bad).0 < 40);
}
