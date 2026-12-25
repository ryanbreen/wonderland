//! Clusters that no file has: bad ones, and chains whose file is gone.
use super::{
    counted,
    short::{self, Name, END},
    survey::Bits,
    tree::Slot,
    Check,
};
use crate::volume::{Link, Source};
use std::{
    collections::{HashMap, HashSet},
    io::Result,
};

impl Check<'_> {
    fn is_lost(&self, n: u32) -> bool {
        self.owners[n as usize] == 0 && !matches!(self.volume.link(n), Link::Free | Link::Bad)
    }

    pub fn lost(&mut self) -> Result<()> {
        self.keep_other_text()?;
        let all = 2..self.volume.count + 2;
        if self.set.test {
            if self.set.verbose {
                self.ask.say("Checking for bad clusters.")?;
            }
            for n in all.clone() {
                if self.owners[n as usize] == 0
                    && self.volume.link(n) != Link::Bad
                    && !self.volume.is_readable(n)
                {
                    self.ask.say(&format!("Cluster {n} is unreadable."))?;
                    self.volume.set(n, Link::Bad);
                    self.repaired();
                }
            }
        }
        // They may be the rest of a file that this check made shorter.
        let is_kept = self.set.salvage || self.is_cut;
        if self.set.verbose {
            self.ask.say(if is_kept && !self.is_second {
                "Reclaiming unconnected clusters."
            } else {
                "Checking for unused clusters."
            })?;
        }
        if is_kept {
            return self.keep_lost();
        }
        let mut count = 0;
        for n in all {
            if self.is_lost(n) {
                let is_marked = self.is_marked(n);
                let link = if is_marked { Link::Bad } else { Link::Free };
                self.volume.set(n, link);
                self.freed.add(n);
                count += 1;
            }
        }
        if count != 0 {
            self.repaired();
            self.reclaimed(count, "")?;
        }
        self.step()
    }
    fn reclaimed(&mut self, count: u64, how: &str) -> Result<()> {
        let clusters = counted(count, "unused cluster");
        let bytes = count * u64::from(self.volume.cluster);
        self.ask
            .say(&format!("Reclaimed {clusters} ({bytes} bytes){how}."))
    }

    /// Where the tables differ, a file may have clusters in the other one that
    /// are free or marked bad in this one. They become a lost chain, a bad one by a copy.
    fn keep_other_text(&mut self) -> Result<()> {
        if self.volume.other.is_none() {
            return Ok(());
        }
        for id in 1..self.nodes.len() as u32 {
            let node = &self.nodes[id as usize];
            if node.is_gone || node.is_dir() || !self.volume.has(node.start) {
                continue;
            }
            let need = node.old_size.div_ceil(self.volume.cluster);
            let mut at = Some(node.start);
            let mut found = Vec::new();
            // A loop in the other table comes back to where it was.
            let mut seen = HashSet::new();
            for _ in 0..need {
                let Some(n) = at.filter(|&n| seen.insert(n)) else {
                    break;
                };
                let link = self.volume.link_in_other(n);
                if self.owners[n as usize] == 0 {
                    match self.volume.link(n) {
                        Link::Free => found.push(n),
                        Link::Bad if self.is_worth_saving(n) => {
                            match self.save_bad(n)? {
                                Some(new) => found.push(new),
                                // A chain can still end there.
                                None if !found.is_empty() => found.push(n),
                                None => {
                                    self.saved.insert(n);
                                    self.stranded.push(n);
                                    self.is_cut = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                at = match link {
                    Some(Link::Next(next)) => Some(next),
                    _ => None,
                };
            }
            if found.is_empty() {
                continue;
            }
            let more = counted(found.len() as u64, "other cluster");
            self.report(
                id,
                &format!("  The other FAT has {more} for this file. Keeping them."),
            )?;
            for (i, &n) in found.iter().enumerate() {
                let next = found.get(i + 1).copied();
                if self.volume.link(n) != Link::Bad {
                    self.volume.set(n, next.map_or(Link::End, Link::Next));
                }
            }
            self.is_cut = true;
            self.repaired();
        }
        // The file itself may be one that only the other table leads to.
        let is_left = |check: &Self, n: u32| {
            check.volume.has(n)
                && check.other_text.as_ref().is_some_and(|text| text.has(n))
                && check.owners[n as usize] == 0
                && check.volume.link(n) == Link::Free
        };
        let left: Vec<u32> = (2..self.volume.count + 2)
            .filter(|&n| is_left(self, n))
            .collect();
        let next = |&n: &u32| match self.volume.link_in_other(n) {
            Some(Link::Next(next)) if is_left(self, next) => Link::Next(next),
            _ => Link::End,
        };
        let links: Vec<Link> = left.iter().map(next).collect();
        for (&n, link) in left.iter().zip(links) {
            self.volume.set(n, link);
        }
        if !left.is_empty() {
            self.ask.say(&format!(
                "The other FAT has {} for files that this one does not lead to. Keeping them.",
                counted(left.len() as u64, "cluster")
            ))?;
            self.is_cut = true;
            self.repaired();
        }
        Ok(())
    }

    /// Whether a cluster that is marked bad has text that no good one has.
    fn is_worth_saving(&self, n: u32) -> bool {
        self.volume.link(n) == Link::Bad
            && self.owners[n as usize] == 0
            && !self.saved.contains(&n)
            && self.volume.is_readable(n)
    }
    /// Copy the text of a bad cluster to a good one, if there is room. If not, the
    /// cluster keeps it.
    fn save_bad(&mut self, n: u32) -> Result<Option<u32>> {
        let new = self.take_free(1)?.and_then(|new| new.first().copied());
        if let Some(new) = new {
            self.volume.fill(Source::Cluster(n), new);
            self.saved.insert(n);
        } else {
            self.is_damage_left = true;
            self.ask.say(&format!(
                "Cluster {n} is marked bad. There is no room for a copy."
            ))?;
        }
        Ok(new)
    }

    /// Give each lost chain a file in the root directory.
    fn keep_lost(&mut self) -> Result<()> {
        let all = 2..self.volume.count + 2;
        let mut followed = Bits::new(self.volume.count + 2);
        let mut found = false;
        let mut stranded = Vec::new();
        for n in std::mem::take(&mut self.stranded) {
            if self.owners[n as usize] != 0 || self.volume.link(n) != Link::Bad {
                continue;
            }
            match self.save_bad(n)? {
                Some(new) => self.volume.set(new, Link::End),
                None => stranded.push(n),
            }
        }
        let mut lost: Vec<u32> = all.clone().rev().filter(|&n| self.is_lost(n)).collect();
        // Those that only the other table marks as bad move to good ones.
        let mut moved = HashMap::new();
        for n in &mut lost {
            if !self.is_marked(*n) {
                continue;
            }
            let link = self.volume.link(*n);
            if !self.volume.is_readable(*n) {
                self.volume.set(*n, Link::Bad);
                continue;
            }
            let Some(new) = self.save_bad(*n)? else {
                continue;
            };
            self.volume.set(new, link);
            self.volume.set(*n, Link::Bad);
            moved.insert(*n, new);
            *n = new;
        }
        while let Some(n) = lost.pop() {
            found = true;
            let Link::Next(next) = self.volume.link(n) else {
                continue;
            };
            let next = match moved.get(&next) {
                Some(&new) => {
                    self.volume.set(n, Link::Next(new));
                    new
                }
                None => next,
            };
            if self.is_worth_saving(next) && followed.add(next) {
                let after = self.next_of(next);
                match self.save_bad(next)? {
                    Some(new) => {
                        self.volume.set(n, Link::Next(new));
                        self.volume.set(new, after.map_or(Link::End, Link::Next));
                        self.repaired();
                        followed.add(new);
                        lost.push(new);
                    }
                    // It is the last one then, and keeps its mark.
                    None => {}
                }
            } else if self.volume.link(next) == Link::Free && self.owners[next as usize] == 0 {
                // It may still have text of the file, as at the end of a file with a name.
                followed.add(next);
                self.volume.set(next, Link::End);
                self.repaired();
            } else if !self.is_lost(next) || !followed.add(next) {
                // A chain that runs into a file, or into another chain, ends there.
                self.volume.set(n, Link::End);
                self.repaired();
            }
        }
        if !found && stranded.is_empty() {
            return Ok(());
        }
        let mut heads: Vec<u32> = all
            .clone()
            .filter(|&n| self.is_lost(n) && !followed.has(n))
            .collect();
        let mut seen = Bits::new(self.volume.count + 2);
        for &head in &heads {
            for n in self.clusters(head) {
                seen.add(n);
            }
        }
        for n in all {
            if !self.is_lost(n) || seen.has(n) {
                continue;
            }
            // Each cluster of what is left has one before it: these are rings.
            let Link::Next(head) = self.volume.link(n) else {
                continue;
            };
            self.ask
                .say(&format!("Broke cycle at cluster {n} in free chain."))?;
            self.volume.set(n, Link::End);
            self.repaired();
            for n in self.clusters(head) {
                seen.add(n);
            }
            heads.push(head);
        }
        heads.extend(stranded.iter().filter(|&&n| !followed.has(n)));
        heads.sort_unstable();
        self.record(&heads)
    }
    fn record(&mut self, heads: &[u32]) -> Result<()> {
        if self.within(0, |check| check.record_all(heads))?.is_none() {
            let lost = heads.iter().map(|&head| self.clusters(head).len() as u64);
            let lost = counted(lost.sum(), "lost cluster");
            self.ask.say(&format!("Leaving {lost} in place."))?;
        }
        Ok(())
    }
    fn record_all(&mut self, heads: &[u32]) -> Result<()> {
        self.own(0)?;
        let mut slots = self.slots(0)?;
        let mut taken: HashSet<Name> = slots
            .iter()
            .filter(|s| !s.is_free())
            .map(|s| s.name().map(|b| b.to_ascii_uppercase()))
            .collect();
        // The size of a file is a number of 32 bits.
        let most = (u32::MAX / self.volume.cluster) as usize;
        let (mut clusters, mut chains, mut left) = (0, 0, 0);
        let (mut number, mut from) = (0, 0);
        for &head in heads {
            let chain = self.clusters(head);
            for piece in chain.chunks(most) {
                if left == 0
                    && self.record_one(piece, &mut slots, &mut taken, &mut number, &mut from)?
                {
                    clusters += piece.len() as u64;
                    chains += 1;
                } else {
                    left += piece.len() as u64;
                }
            }
        }
        if chains != 0 {
            self.reclaimed(clusters, &format!(" in {}", counted(chains, "chain")))?;
        }
        if left != 0 {
            self.is_damage_left = true;
            let lost = counted(left, "lost cluster");
            self.ask.say(&format!(
                "Root directory has no room for more files. Leaving {lost} in place."
            ))?;
        }
        self.step()
    }
    /// The next FSCKnnnn.REC, or `false` if there is no name or no slot for it.
    fn record_one(
        &mut self,
        piece: &[u32],
        slots: &mut Vec<Slot>,
        taken: &mut HashSet<Name>,
        number: &mut u32,
        from: &mut usize,
    ) -> Result<bool> {
        let name = loop {
            if *number > 9999 {
                return Ok(false);
            }
            let name = format!("FSCK{number:04}REC");
            *number += 1;
            if let Ok(name) = Name::try_from(name.as_bytes()) {
                if taken.insert(name) {
                    break name;
                }
            }
        };
        let (Some(at), Some(&last)) = (self.free_slots(0, slots, 1, *from)?, piece.last()) else {
            return Ok(false);
        };
        *from = at;
        self.is_end_moved |= slots[at].raw[0] == END && slots[at..].iter().any(|s| !s.is_free());
        if !matches!(self.volume.link(last), Link::End | Link::Bad) {
            self.volume.set(last, Link::End);
        }
        let mut raw = [0; 32];
        raw[..11].copy_from_slice(&name);
        self.set_start(&mut raw, piece[0]);
        let bytes = piece.len() as u32 * self.volume.cluster;
        raw[28..].copy_from_slice(&bytes.to_le_bytes());
        self.put_slot(&mut slots[at], raw)?;
        self.files += 1;
        // They are part of a file from here on.
        for &n in piece {
            self.owners[n as usize] = u32::MAX;
        }
        debug_assert!(!short::is_broken(&name, true));
        Ok(true)
    }

    /// Link the clusters of an undeleted file again. A deletion frees them, and
    /// keeps the first and the size.
    pub fn relink(&mut self, slot: &mut Slot) -> Result<()> {
        let start = super::tree::start_of(&slot.raw, self.volume.width);
        let size = crate::volume::long(&slot.raw, 28);
        let need = size.div_ceil(self.volume.cluster);
        if need == 0 {
            return Ok(());
        }
        let is_free = |check: &Self, n: u32| {
            check.volume.has(n)
                && check.volume.link(n) == Link::Free
                && !check.named.as_ref().is_some_and(|named| named.has(n))
        };
        let mut count = 0;
        let last = self.volume.count + 1;
        let is_named = self.named()?.has(start.min(last));
        if self.volume.has(start) && !is_named && self.volume.link(start) != Link::Free {
            // It is still a chain.
            count = (self.clusters(start).len() as u32).min(need);
        } else {
            while count < need && is_free(self, start.saturating_add(count)) {
                let n = start + count;
                if count != 0 {
                    self.volume.set(n - 1, Link::Next(n));
                }
                self.volume.set(n, Link::End);
                count += 1;
            }
        }
        if count < need {
            self.ask.say(&format!(
                "Warning: Did only undelete {count} of {}.",
                counted(need.into(), "cluster")
            ))?;
        }
        if count == 0 {
            let mut raw = slot.raw;
            self.set_start(&mut raw, 0);
            raw[28..].fill(0);
            self.put_slot(slot, raw)?;
        }
        Ok(())
    }
}
