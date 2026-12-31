//! The files that count what each user, group, and project has. Their layout is from
//! files that Debian 13's mke2fs and e2fsck made.
//!
//! A file has pieces of 1 KiB. The first is a header, and the second is the root of a
//! tree by the four bytes of a number, highest first, whose last pieces name those with
//! the records.
use super::grow::Grown;
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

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
impl Found {
    /// How many numbers have a limit.
    pub fn limited(&self) -> usize {
        self.limits
            .records
            .values()
            .filter(|record| limited(record))
            .count()
    }
}
/// Whether a record has more than its number and what is counted.
fn limited(record: &[u8]) -> bool {
    let counted = |at| matches!(at, 0..4 | 24..32 | 48..56);
    (0..RECORD).any(|at| !counted(at) && record[at] != 0)
}
/// Whether a piece of a file with `end` pieces that no way leads to reads as one with
/// records, and not as one of the tree.
fn is_leaf(piece: &[u8], records: &[(usize, &[u8], bool)], end: usize) -> bool {
    let numbers: BTreeSet<_> = records.iter().map(|record| record.0).collect();
    let shaped = (1..=RECORDS).contains(&records.len())
        && word(piece, 8) == records.len()
        && piece[10..16].iter().all(|&b| b == 0)
        && numbers.len() == records.len()
        && records.iter().all(|(_, record, _)| long(record, 4) == 0);
    // In a tree, all are numbers of pieces. Small values in records look like that too, but
    // the upper half of each is empty.
    let words = || piece.chunks_exact(4).map(|entry| long(entry, 0));
    let tree = words().all(|entry| entry == 0 || (2..end).contains(&entry));
    let upper = words().skip(5).step_by(2).any(|entry| entry != 0);
    shaped && !(tree && upper)
}
/// Read a file with this mark, which has these pieces, in order. Each is read when it is
/// needed, so that no more of a file is held than its records. The file is sound when the
/// tree leads to each record once, and nothing is beside it. Else the records of all pieces
/// that read as such are there, whatever leads to them.
pub(crate) fn read_file(
    places: &[Range<usize>],
    mut piece: impl FnMut(usize) -> Option<Vec<u8>>,
    mark: u32,
) -> Found {
    let mut found = Found::default();
    let end = places.last().map_or(0, |run| run.end);
    let own: usize = places.iter().map(|run| run.len()).sum();
    // One with a hole is damaged too.
    found.damaged = own != end;
    let head = piece(0).unwrap_or_else(|| vec![0; PIECE]);
    // The header says how many pieces are in use.
    let mut count = end;
    if long(&head, 0) == mark as usize && long(&head, 4) == 1 {
        found.limits.words = [8, 12, 16].map(|at| long(&head, at));
        count = count.min(long(&head, 20));
        found.damaged |= count != long(&head, 20);
    } else {
        found.damaged = true;
        if FILES
            .iter()
            .any(|&(_, known, _)| long(&head, 0) == known as usize)
        {
            // It is a file of another kind, or of a version with other records.
            return found;
        }
    }
    let mut tree = BTreeSet::new();
    // Where the tree leads for each number, and how often it leads to a piece.
    let mut ways = BTreeMap::new();
    let mut leaves = BTreeMap::new();
    let mut open = vec![(1, 0, 4)];
    while let Some((n, above, levels)) = open.pop() {
        let list = Some(n).filter(|&n| tree.insert(n)).and_then(&mut piece);
        let Some(list) = list else {
            found.damaged = true;
            continue;
        };
        for (i, entry) in list.chunks_exact(4).enumerate() {
            let (entry, number) = (long(entry, 0), above << 8 | i);
            if entry == 0 {
                continue;
            }
            found.damaged |= !(2..count).contains(&entry);
            if !(2..end).contains(&entry) {
                continue;
            }
            if levels > 1 {
                open.push((entry, number, levels - 1));
            } else {
                ways.insert(number, entry);
                *leaves.entry(entry).or_insert(0) += 1;
            }
        }
    }
    // How many records the tree leads to, and how many pieces a new file needs for those that
    // are kept, besides the last ones.
    let (mut right, mut need) = (0, 2);
    for n in places.iter().cloned().flatten().filter(|&n| n > 1) {
        let Some(piece) = piece(n) else {
            found.damaged = true;
            continue;
        };
        let records = piece[16..].chunks_exact(RECORD);
        let records = records.filter(|record| record.iter().any(|&b| b != 0));
        let records: Vec<_> = records
            .map(|record| (long(record, 0), record))
            .map(|(number, record)| (number, record, ways.get(&number) == Some(&n)))
            .collect();
        let known = records.iter().filter(|record| record.2).count();
        right += known;
        // One that is free has nothing but its place in a list.
        let sound = match (leaves.get(&n), tree.contains(&n)) {
            (Some(&led), false) => [records.len(), led, word(&piece, 8)] == [known; 3],
            (None, true) => true,
            (None, false) => piece[8..].iter().all(|&b| b == 0),
            _ => false,
        };
        found.damaged |= !sound;
        if known == 0 && !is_leaf(&piece, &records, end) {
            continue;
        }
        let kept = &mut found.limits.records;
        for (number, record, known) in records {
            if kept.contains_key(&number) {
                found.damaged = true;
                if known {
                    kept.insert(number, record.to_vec());
                }
                continue;
            }
            // Records of numbers far apart need many more pieces than they have here. A new
            // file gets no larger for them than this one is, or than 4 MiB.
            let near = |shift: usize| number >> shift << shift..=number | (1 << shift) - 1;
            let alone = |&shift: &usize| kept.range(near(shift)).next().is_none();
            let more = [8, 16, 24].iter().filter(|shift| alone(shift)).count();
            if need + more + (kept.len() + 1).div_ceil(RECORDS) > own.max(4096) {
                found.damaged = true;
                continue;
            }
            need += more;
            found.order.push(number);
            kept.insert(number, record.to_vec());
        }
    }
    found.damaged |= right != ways.len();
    found
}

/// The pieces of a file.
pub(crate) fn pieces(mark: u32, usage: &Usage, limits: &Limits) -> Vec<Vec<u8>> {
    let mut all = vec![vec![0; PIECE]; 2];
    let mut open = 0;
    // Who has nothing now can still have a limit.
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
            let n = i * PIECE / size;
            if places[n].is_some() {
                continue;
            }
            // What is in the same cluster of the file stays together.
            let ratio = self.opt.cluster;
            let first = n - n % ratio;
            let near = (first..places.len().min(first + ratio)).find_map(|k| Some((k, places[k]?)));
            places[n] = Some(match near {
                Some((k, at)) => at + n - k,
                None => self.space.take_run(0, 1).ok_or_else(full)?.start + n % ratio,
            });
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
        let (body, index) = map.finish(self.opt.sums().then(|| self.seed(number)));
        let map = Map {
            blocks: vec![0; places.len()],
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
    read_file(&[0..all.len()], |n| all.get(n).cloned(), 1)
}
#[test]
fn every_owner_is_found_by_its_number() {
    // More than one piece has records of, and far apart.
    let owners = (0..40).map(|i| (i * i * 70_001, (i + 1, i << 30)));
    let usage: Usage = owners.collect();
    let all = pieces(1, &usage, &Limits::default());
    assert_eq!(long(&all[0], 20), all.len());
    let Found {
        order,
        mut limits,
        damaged,
    } = read(&all);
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

/// A file with these numbers, each of which has a limit.
#[cfg(test)]
fn with_limits(numbers: impl Iterator<Item = usize>) -> Vec<Vec<u8>> {
    let mut limits = Limits::default();
    for number in numbers {
        let mut record = vec![0; RECORD];
        put32(&mut record, 0, number);
        record[40] = 9;
        limits.records.insert(number, record);
    }
    limits.words[0] = 77;
    let usage = limits.records.keys().map(|&number| (number, (1, 4096)));
    pieces(1, &usage.collect(), &limits)
}

/// Whatever is wrong in the tree or beside it, the file is not taken for a sound one, and
/// every piece with records gives them, also when no way leads to it.
#[test]
fn a_bad_tree_costs_no_limits() {
    // Three pieces with records in one part of the tree, and one of a number far away.
    let numbers = || (0..42).map(|i| 1000 + i * 10).chain([70_000_000]);
    let all = with_limits(numbers());
    let whole = read(&all);
    assert!(!whole.damaged && whole.limited() == 43 && whole.order.iter().copied().eq(numbers()));
    let kept = |all: &[Vec<u8>], what: &str| {
        let found = read(all);
        assert!(found.damaged, "{what}");
        assert!(found
            .limits
            .records
            .iter()
            .all(|(n, r)| r[40] == 9 && numbers().any(|m| m == *n)));
        (found.limited(), found.limits.words[0])
    };
    let is_tree = |n: usize| all[n][16..].chunks(RECORD).all(|r| r.get(49) != Some(&16));
    let tree: Vec<_> = (1..all.len()).filter(|&n| is_tree(n)).collect();
    // The root, two levels of two pieces, and four pieces that lead to the records.
    assert_eq!((tree.len(), all.len()), (9, 14));
    for &n in &tree {
        for at in (0..PIECE).step_by(4).filter(|&at| long(&all[n], at) != 0) {
            // Nothing, the header, the root, each piece, one past the end, and nonsense.
            for wrong in (0..all.len() + 1).chain([5_000_000, usize::MAX >> 32]) {
                if wrong == long(&all[n], at) {
                    continue;
                }
                let mut bad = all.clone();
                put32(&mut bad[n], at, wrong);
                assert_eq!(kept(&bad, &format!("{n} {at} {wrong}")), (43, 77));
            }
        }
        // An entry too many, and the piece without anything or with nonsense.
        let mut bad = all.clone();
        let free = (0..PIECE).step_by(4).find(|&at| long(&all[n], at) == 0);
        put32(&mut bad[n], free.unwrap(), all.len() - 1);
        assert_eq!(kept(&bad, "one more"), (43, 77));
        for byte in [0, 0xa5] {
            bad[n].fill(byte);
            assert_eq!(kept(&bad, "all of a piece"), (43, 77));
        }
    }
    // A piece with records of nobody, or with another count of them.
    let leaf = (2..all.len()).find(|n| !tree.contains(n)).unwrap();
    let mut bad = all.clone();
    bad[leaf].fill(0xa5);
    assert_eq!(kept(&bad, "a leaf"), (43 - RECORDS, 77));
    bad = all.clone();
    bad[leaf][8] -= 1;
    assert_eq!(kept(&bad, "a count"), (43, 77));
    // One that is there twice, or behind the end.
    bad = all.clone();
    bad.push(all[leaf].clone());
    assert_eq!(kept(&bad, "a copy"), (43, 77));
    // The header alone, or its count, and one of another kind.
    for count in [0, 5, all.len() + 1, usize::MAX >> 32] {
        bad = all.clone();
        put32(&mut bad[0], 20, count);
        assert_eq!(kept(&bad, "the count of the header"), (43, 77));
    }
    bad = all.clone();
    bad[0].fill(0);
    assert_eq!(kept(&bad, "the header"), (43, 7 * 86400));
    put32(&mut bad[0], 0, FILES[1].1 as usize);
    assert_eq!(kept(&bad, "another kind").0, 0);
    // A hole.
    let holed = [0..leaf, leaf + 1..all.len()];
    let found = read_file(&holed, |n| Some(all[n].clone()), 1);
    assert!(found.damaged && found.limited() == 43 - RECORDS);
}

/// Pieces of records that no tree leads to can name numbers so far apart that a new file
/// for them would need forty times the room.
#[test]
fn a_made_up_file_gets_no_larger() {
    let count = 3000;
    let piece = |n: usize| {
        let mut piece = vec![0; PIECE];
        if n > 1 {
            put(&mut piece, 8, RECORDS);
            for i in 0..RECORDS {
                let number = (n * RECORDS + i) * 65_537 % (1 << 32);
                put32(&mut piece, 16 + i * RECORD, number);
                piece[16 + i * RECORD + 40] = 9;
            }
        }
        Some(piece)
    };
    let found = read_file(&[0..count], piece, 1);
    assert!(found.damaged);
    let made = pieces(1, &Usage::new(), &found.limits).len();
    assert!((4000..=4096).contains(&made), "{made}");
}
