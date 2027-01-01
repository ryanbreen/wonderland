//! Where the bitmaps and the inodes of a group lie when its descriptor is damaged
//! with every copy of it. Volumes are laid out by a rule, so that the descriptors
//! of other groups tell, or the rule itself. What lies there must agree.
use super::super::layout::*;
use super::super::*;
use super::copies::{is_sound, needs};
use super::volume::Volume;
use super::{inode_sum, stored_sum, Word};
use crate::bit;
use std::collections::{BTreeMap, BTreeSet};

/// The bitmap of blocks, that of inodes, and the table of inodes.
pub(super) type Places = [usize; 3];

/// How many descriptors on each side are asked.
/// What can speak for the places of the bitmaps.
const SIGNS: usize = 6;
const NEAR: usize = 4;

pub(super) fn places(group: &Group) -> Places {
    [group.block_map, group.inode_map, group.table]
}

/// The groups with sound descriptors, once in their order, and once with those together
/// that have the same place among the groups that keep theirs in one of them.
type Sound = BTreeSet<(Option<usize>, usize)>;
/// How many groups that follow each other keep theirs together.
fn flex(disk: &Disk) -> usize {
    if disk.incompat() & FLEX != 0 {
        1 << usize::from(disk.sb[0x174]).min(31)
    } else {
        1
    }
}

impl Volume<'_> {
    /// Whether a descriptor leads to where a group can keep something.
    pub fn is_placed(&self, group: &Group, g: usize) -> bool {
        let counts = [1, 1, self.disk.table];
        let mut each = places(group).into_iter().zip(counts);
        each.all(|(at, count)| self.disk.places(g, at, count))
    }
    /// Use what is found of the first group while the journal is looked for, whose
    /// inode is there. The answer is what the descriptor was, and what it is.
    pub fn lend(&mut self) -> Result<Option<[Vec<u8>; 2]>> {
        let group = self.group(0);
        if self.is_placed(&group, 0)
            && (group.expected == Some(group.sum) || !matches!(self.misled(0)?, Word::Wrong(_)))
        {
            return Ok(None);
        }
        let Some(&(found, _)) = self.lost()?.get(&0) else {
            return Ok(None);
        };
        let was = self.table[..self.disk.desc].to_vec();
        let changed = self.changed.clone();
        self.describe(0, |d| d.anew(found));
        self.changed = changed;
        Ok(Some([was, self.table[..self.disk.desc].to_vec()]))
    }
    /// Take it back, so that it is asked about, unless the volume was read again.
    pub fn take_back(&mut self, lent: Option<[Vec<u8>; 2]>) {
        if let Some([was, now]) = lent {
            if self.table.starts_with(&now) {
                self.table[..was.len()].copy_from_slice(&was);
            }
        }
    }
    /// What is found of all groups whose descriptors are damaged: the places, and
    /// how many inodes are free.
    pub fn lost(&mut self) -> Result<BTreeMap<usize, (Places, usize)>> {
        let (disk, len) = (&self.disk, self.disk.desc);
        let mut used = needs(disk);
        let (mut left, mut free) = (Vec::new(), 0);
        let (flex, mut sound) = (flex(disk), Sound::new());
        for (g, d) in self.table.chunks_exact(len).enumerate() {
            if !is_sound(disk, g, d) {
                left.push(g);
                continue;
            }
            sound.extend([(None, g), (Some(g % flex), g)]);
            let group = disk.described(g, d);
            free += group.free_inodes;
            for (at, count) in places(&group).into_iter().zip([1, 1, disk.table]) {
                used.claim(at, count, |_| {});
            }
        }
        // A copy of the superblock is too old to tell what is in use.
        let all = if self.copy.is_some() {
            0
        } else {
            long(&disk.sb, 16)
        };
        let mut found = BTreeMap::new();
        let total = left.len();
        loop {
            let before = left.len();
            for g in std::mem::take(&mut left) {
                // Where nothing is in use, only the count in the superblock can say
                // that it is not elsewhere.
                let empty = free + (total - found.len()) * self.disk.ipg <= all;
                let mut tried = Vec::new();
                let mut best: Option<(usize, (Places, usize))> = None;
                for at in self.candidates(g, &sound) {
                    let blocks = at.into_iter().zip([1, 1, self.disk.table]);
                    let mut clear = !tried.contains(&at)
                        && blocks.clone().all(|(at, n)| self.disk.places(g, at, n));
                    clear = clear
                        && blocks.clone().enumerate().all(|(i, (at, n))| {
                            used.within(at..at + n).is_empty()
                                && blocks
                                    .clone()
                                    .skip(i + 1)
                                    .all(|(other, m)| other >= at + n || other + m <= at)
                        });
                    tried.push(at);
                    let fits = if clear {
                        self.fits(g, at, empty)?
                    } else {
                        None
                    };
                    let Some(unused) = fits else {
                        continue;
                    };
                    let signs = self.signs(g, at);
                    if best.is_none_or(|(most, _)| signs > most) {
                        best = Some((signs, (at, unused)));
                    }
                    if signs == SIGNS {
                        break;
                    }
                }
                let Some((at, unused)) = best.map(|(_, fits)| fits) else {
                    left.push(g);
                    continue;
                };
                free += unused;
                for (at, count) in at.into_iter().zip([1, 1, self.disk.table]) {
                    used.claim(at, count, |_| {});
                }
                found.insert(g, (at, unused));
            }
            if left.is_empty() || left.len() == before {
                return Ok(found);
            }
        }
    }
    /// Where a group can have its bitmaps and its inodes: where its descriptor says,
    /// where they are as in the groups beside it, and where a new volume has them.
    fn candidates(&self, g: usize, sound: &Sound) -> Vec<Places> {
        let disk = &self.disk;
        let flex = flex(disk);
        let mut all = vec![places(&self.group(g))];
        let lead = |g: usize| g - g % flex;
        // The first block after what a group holds of the superblock and the
        // descriptors.
        let after = |g: usize| {
            let copies = disk.copies(g);
            let start = disk.start(g) + copies.superblock.iter().len();
            start + copies.descriptors.map_or(0, |(_, count)| count) + copies.reserved
        };
        // Those beside it, of the same groups together, and those with the same place
        // among the others.
        let beside = match flex {
            1 => 0..disk.count,
            _ => lead(g)..lead(g) + flex,
        };
        for (place, all_of) in [(None, beside), (Some(g % flex), 0..disk.count)] {
            let below = sound.range((place, all_of.start)..(place, g)).rev();
            let above = sound.range((place, g + 1)..(place, all_of.end.max(g + 1)));
            for &(_, h) in below.take(NEAR).chain(above.take(NEAR)) {
                let there = places(&self.group(h));
                let moved = |i: usize| {
                    let (from, to) = if lead(h) == lead(g) {
                        let each = [1, 1, disk.table][i];
                        (h * each, g * each)
                    } else {
                        (after(lead(h)), after(lead(g)))
                    };
                    (there[i] + to).saturating_sub(from)
                };
                all.push([0, 1, 2].map(moved));
            }
        }
        let (start, i) = (after(lead(g)), g % flex);
        for room in [flex, flex.min(disk.count - lead(g))] {
            let table = start + 2 * room + i * disk.table;
            all.push([start + i, start + room + i, table]);
        }
        all
    }
    /// How much says that the bitmaps of a group are in these places, up to `SIGNS`: what
    /// the group itself has is in use there, and so are its inodes, and a copy of its
    /// descriptor names them. Any of that can be damaged, and a bitmap that no inode needed
    /// yet was never written.
    fn signs(&mut self, g: usize, at: Places) -> usize {
        let inodes = (self.block(at[1]), self.run(at[2], self.disk.table));
        let (Ok(used), Ok(table)) = inodes else {
            return 0;
        };
        let most = |bits: &mut dyn Iterator<Item = bool>| {
            let (mut all, mut set) = (0, 0);
            bits.for_each(|is_set| {
                all += 1;
                set += usize::from(is_set);
            });
            set * 8 >= all * 7
        };
        let copied = self.copies_of(g).contains(&at);
        let disk = &self.disk;
        let inodes = table.chunks_exact(disk.inode_bytes()).take(disk.ipg);
        let there = inodes
            .enumerate()
            .filter(|(_, inode)| word(inode, 0) != 0 && word(inode, 26) != 0);
        let known = most(&mut there.map(|(i, _)| bit(&used, i)));
        // Behind the last inode all bits are set.
        let filled = most(&mut (disk.ipg..disk.size * 8).map(|i| bit(&used, i)));
        // Groups that keep their tables together have them in one of them.
        let mut maps = BTreeMap::new();
        let (first, per, ratio) = (disk.first, disk.per, disk.ratio);
        let (tables, size) = (at[2], disk.table);
        let mut taken = |block: usize| {
            let (h, i) = ((block - first) / per, (block - first) % per);
            let map = maps.entry(h).or_insert_with(|| {
                let other = self.group(h).block_map;
                self.block(if h == g { at[0] } else { other }).ok()
            });
            map.as_ref().is_some_and(|map| bit(map, i / ratio))
        };
        let own = [taken(at[0]), taken(at[1])];
        let table = most(&mut (tables..tables + size).map(taken));
        let signs = [known, filled, own[0], own[1], table, copied];
        signs.into_iter().filter(|&sign| sign).count()
    }
    /// Whether the inodes of a group lie in a place: they have the right checksums
    /// there, or those in use are the ones that the bitmap says. A place without
    /// any counts only where that can be. The answer is how many are free.
    fn fits(&mut self, g: usize, at: Places, empty: bool) -> Result<Option<usize>> {
        let ipg = self.disk.ipg;
        let (Ok(map), Ok(table)) = (self.block(at[1]), self.run(at[2], self.disk.table)) else {
            return Ok(None);
        };
        let first = self.first_inode();
        let (mut right, mut wrong, mut used) = (0, 0, 0);
        for (i, inode) in table
            .chunks_exact(self.disk.inode_bytes())
            .take(ipg)
            .enumerate()
        {
            let n = g * ipg + i + 1;
            let there = word(inode, 0) != 0 && word(inode, 26) != 0;
            used += usize::from(there || n < first);
            let blank = inode.iter().all(|&b| b == 0);
            let agrees = if self.disk.has_sums() {
                blank || inode_sum(self.disk.seed, n, inode) == stored_sum(inode)
            } else {
                n < first || there == bit(&map, i)
            };
            wrong += usize::from(!agrees);
            right += usize::from(agrees && there);
        }
        let known = if right == 0 {
            // The first group has the root.
            empty && g > 0 && wrong == 0 && (0..ipg).all(|i| !bit(&map, i))
        } else {
            // A few can be damaged as well.
            wrong * 8 <= right
        };
        Ok(known.then(|| ipg - used))
    }
}
