//! The clusters of one file: its chain in the table against its size, and
//! against the chains of the files before it.
use super::{
    counted,
    survey::has_dots,
    tree::{start_of, DIR_BIT, DIR_BYTES, DIR_SLOTS},
    Check,
};
use crate::volume::{fail, Link, Source};
use std::{collections::HashSet, io::Result};

/// How the check goes on after a file.
#[derive(PartialEq, Eq)]
pub enum Next {
    File,
    /// A directory was cut that was read already.
    Restart,
}

/// How far the chain of a file was followed.
struct Walk {
    id: u32,
    is_dir: bool,
    /// The bytes that the entry says, or those that a directory can have.
    size: u64,
    last: Option<u32>,
    count: u64,
    at: Option<u32>,
}

impl Check<'_> {
    pub fn chain(&mut self, id: u32) -> Result<Next> {
        let node = &self.nodes[id as usize];
        let is_dir = node.is_dir();
        if is_dir && id != 0 && !self.may_be_directory(id)? {
            return Ok(Next::File);
        }
        let node = &self.nodes[id as usize];
        let mut walk = Walk {
            id,
            is_dir,
            size: if is_dir { DIR_BYTES } else { node.size.into() },
            last: None,
            count: 0,
            at: (node.start != 0).then_some(node.start),
        };
        let bytes = u64::from(self.volume.cluster);
        let limit = self.volume.count + 1;
        if let Some(start) = walk.at.filter(|&n| !self.volume.has(n)) {
            let text = match start {
                1 => "  Bad start cluster 1. Truncating file.".into(),
                _ => format!("  Start cluster beyond limit ({start} > {limit}). Truncating file."),
            };
            self.report(id, &text)?;
            self.cut(&mut walk)?;
            self.is_cut = true;
        }
        while let Some(at) = walk.at {
            let has = walk.count * bytes;
            let owner = self.owners[at as usize];
            if owner == id + 1 {
                let kept = counted(walk.count, "cluster");
                self.report(
                    id,
                    &format!("  Circular cluster chain. Truncating to {kept}."),
                )?;
                self.cut(&mut walk)?;
                self.is_cut = true;
            } else if has >= walk.size && self.volume.link(at) == Link::Free {
                self.report(
                    id,
                    &format!("  Contains a free cluster ({at}). Assuming EOF."),
                )?;
                self.cut(&mut walk)?;
            } else if has >= walk.size {
                let size = walk.size;
                let text = if is_dir {
                    format!("  Directory has more than {DIR_SLOTS} entries. Truncating it.")
                } else {
                    format!(
                        "  File size is {size} bytes, cluster chain length is > {has} bytes.\n  \
                         Truncating file to {size} bytes."
                    )
                };
                self.report(id, &text)?;
                self.cut(&mut walk)?;
                self.is_cut = true;
            } else if owner != 0 {
                if self.shared(owner - 1, &mut walk, at)? == Next::Restart {
                    return Ok(Next::Restart);
                }
            } else if self.set.test && !self.volume.is_readable(at) {
                self.unreadable(&mut walk, at)?;
            } else if is_dir && !self.is_own(&walk, at)? && self.is_text(at) {
                self.part_from_file(&mut walk, at)?;
            } else {
                match self.volume.link(at) {
                    Link::Next(next) => self.claim(&mut walk, at, Some(next)),
                    Link::End | Link::Outside(_) => {
                        let next = self.rest_elsewhere(&walk, at)?;
                        self.claim(&mut walk, at, next);
                    }
                    Link::Free => self.free_in_chain(&mut walk, at)?,
                    Link::Bad => self.bad_in_chain(&mut walk, at)?,
                }
            }
        }
        if is_dir {
            return self.contents(id);
        }
        let has = walk.count * bytes;
        if has < walk.size {
            let size = walk.size;
            self.report(
                id,
                &format!(
                    "  File size is {size} bytes, cluster chain length is {has} bytes.\n  \
                     Truncating file to {has} bytes."
                ),
            )?;
            self.nodes[id as usize].size = has as u32;
            self.save(id)?;
            self.is_cut = true;
        }
        Ok(Next::File)
    }

    /// Whether the entry of a directory can be one. If not, it is deleted.
    fn may_be_directory(&mut self, id: u32) -> Result<bool> {
        let node = &mut self.nodes[id as usize];
        if node.size != 0 {
            node.size = 0;
            self.save(id)?;
            self.report(id, "  Directory has non-zero size. Fixing it.")?;
        }
        let node = &self.nodes[id as usize];
        let (start, parent) = (node.start, node.parent);
        let above = self.nodes[parent as usize].parent;
        let wrong = if start == 0 {
            " Start does point to root directory. Deleting dir. "
        } else if start == self.nodes[parent as usize].start {
            " Start does point to containing directory. Deleting entry."
        } else if start == self.nodes[above as usize].start {
            " Start does point to containing directory's parent. Deleting entry."
        } else {
            return Ok(true);
        };
        self.report(id, wrong)?;
        self.delete(id)?;
        Ok(false)
    }

    fn claim(&mut self, walk: &mut Walk, at: u32, next: Option<u32>) {
        self.owners[at as usize] = walk.id + 1;
        walk.last = Some(at);
        walk.count += 1;
        walk.at = next;
    }
    /// Let a chain go on with another cluster, or end.
    fn join(&mut self, walk: &Walk, next: Option<u32>) -> Result<()> {
        self.repaired();
        match walk.last {
            Some(last) => {
                // Another file may have gone this way before the cut.
                let old = self.volume.link(last);
                self.cuts.entry(last).or_insert(old);
                self.volume.set(last, next.map_or(Link::End, Link::Next));
                Ok(())
            }
            None => {
                self.nodes[walk.id as usize].start = next.unwrap_or(0);
                self.save(walk.id)
            }
        }
    }
    fn cut(&mut self, walk: &mut Walk) -> Result<()> {
        walk.at = None;
        self.join(walk, None)
    }
    pub fn link_before_cut(&self, at: u32) -> Link {
        match self.cuts.get(&at) {
            Some(&link) => link,
            None => self.volume.link(at),
        }
    }

    /// Whether a cluster of a directory shows that it is the directory's.
    fn is_own(&self, walk: &Walk, at: u32) -> Result<bool> {
        if walk.id == 0 && walk.count == 0 {
            return Ok(true);
        }
        let slots = self.slots_at(self.volume.place(at), self.volume.cluster)?;
        Ok(match walk.count {
            0 => has_dots(&slots) && start_of(&slots[0].raw, self.volume.width) == at,
            _ => self.holds_entries(&slots) && slots.iter().any(|s| !s.is_free()),
        })
    }
    /// A cluster that a directory names, and a file too. New entries in it would be
    /// written over the text of the file.
    fn part_from_file(&mut self, walk: &mut Walk, at: u32) -> Result<()> {
        let text = format!("  Shares cluster {at} with a file.");
        self.is_cut = true;
        if !self.copied.contains(&at) && self.is_part(walk, at)? {
            self.report(walk.id, &format!("{text} Giving it its own copy."))?;
            if self.copy_shared(walk, at)? {
                return Ok(());
            }
            self.ask
                .say("  There is no room for a copy. Truncating it.")?;
        } else {
            self.report(walk.id, &format!("{text} Truncating it."))?;
        }
        self.cut(walk)
    }

    /// Clusters that a file before this one has.
    fn shared(&mut self, first: u32, walk: &mut Walk, at: u32) -> Result<Next> {
        let bytes = u64::from(self.volume.cluster);
        let (a, b) = (self.path(first), self.path(walk.id));
        self.ask.say(&format!("{a}  and\n{b}\n  share clusters."))?;
        let theirs = self.clusters(self.nodes[first as usize].start);
        let place = theirs.iter().position(|&n| n == at).unwrap_or(0);
        let first_is_dir = self.nodes[first as usize].is_dir();
        let restart = if first_is_dir { " and restart" } else { "" };
        let one = format!("Truncate first to {} bytes{restart}", place as u64 * bytes);
        let two = format!("Truncate second to {} bytes", walk.count * bytes);
        let copy = "Give second its own copy";
        let said = two.replacen("Truncate", "  Truncating", 1);
        // A directory has no use for the text of a file, and two have none for the
        // same entries.
        let is_text = walk.is_dir && (self.copied.contains(&at) || !self.is_part(walk, at)?);
        // Two directories with one copy of their entries lose nothing. Two
        // copies would name each file twice.
        let answer = match (first_is_dir && walk.is_dir, first) {
            (true, 0) => {
                self.ask
                    .say(&format!("{said} because first is FAT32 root dir."))?;
                2
            }
            (true, _) => self.ask.ask((&format!("{said}."), 2), &[&one, &two])?,
            (false, 1..) if is_text => self.ask.ask((&format!("{said}."), 2), &[&one, &two])?,
            (false, 0) => {
                1 + self
                    .ask
                    .ask(("  Giving second its own copy.", 2), &[&two, copy])?
            }
            (false, _) => self
                .ask
                .ask(("  Giving second its own copy.", 3), &[&one, &two, copy])?,
        };
        match answer {
            1 => {
                let mut other = Walk {
                    id: first,
                    is_dir: first_is_dir,
                    size: 0,
                    last: place.checked_sub(1).map(|i| theirs[i]),
                    count: 0,
                    at: None,
                };
                self.cut(&mut other)?;
                let size = u64::from(self.nodes[first as usize].size);
                self.nodes[first as usize].size = size.min(place as u64 * bytes) as u32;
                self.save(first)?;
                self.is_cut = true;
                if first_is_dir {
                    return Ok(Next::Restart);
                }
                for &n in &theirs[place..] {
                    self.owners[n as usize] = 0;
                    if let Some(link) = self.cuts.remove(&n) {
                        self.volume.set(n, link);
                    }
                }
                // This cluster has no owner now, so the walk goes on with it.
                Ok(Next::File)
            }
            2 => {
                self.cut(walk)?;
                Ok(Next::File)
            }
            _ if self.copy_shared(walk, at)? => Ok(Next::File),
            _ if walk.is_dir && !(walk.count == 0 && self.is_own(walk, at)?) => {
                // What is repaired in it would be written over the text of the file.
                self.ask
                    .say(&format!("  There is no room for a copy.\n{said}."))?;
                self.cut(walk)?;
                self.is_cut = true;
                Ok(Next::File)
            }
            _ => {
                if walk.is_dir {
                    walk.at = None;
                }
                self.is_damage_left = true;
                self.ask
                    .say("  There is no room for a copy. Leaving them shared.")?;
                Ok(Next::File)
            }
        }
    }
    /// Give a file its own copy of the clusters from here to the end, or to
    /// one that no file has yet. False if there is no room for it: then the walk of a
    /// file goes on behind the clusters that both have.
    fn copy_shared(&mut self, walk: &mut Walk, at: u32) -> Result<bool> {
        let bytes = u64::from(self.volume.cluster);
        let need = walk.size.div_ceil(bytes) - walk.count;
        let mut from = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Some(at);
        let mut rest = None;
        while let Some(n) = next.filter(|&n| (from.len() as u64) < need && seen.insert(n)) {
            let is_free = self.owners[n as usize] == 0;
            if walk.is_dir {
                // It ends where the text of the file begins again.
                let count = walk.count + from.len() as u64;
                if !self.is_part(&Walk { count, ..*walk }, n)? {
                    break;
                }
            } else if is_free {
                rest = Some(n);
                break;
            }
            from.push(n);
            next = match self.link_before_cut(n) {
                Link::Next(n) => Some(n),
                _ => None,
            };
        }
        let Some(new) = self.take_free(from.len())? else {
            if let Some(&last) = from.last().filter(|_| !walk.is_dir) {
                walk.at = rest;
                walk.last = Some(last);
                walk.count += from.len() as u64;
                if let Some(link) = rest.and_then(|_| self.cuts.remove(&last)) {
                    // The other file ends here, but this one does not.
                    self.volume.set(last, link);
                }
            }
            return Ok(false);
        };
        self.join(walk, new.first().copied())?;
        for (i, (&old, &n)) in from.iter().zip(&new).enumerate() {
            let link = new.get(i + 1).copied().or(rest);
            self.volume.set(n, link.map_or(Link::End, Link::Next));
            if walk.is_dir {
                let entries = self
                    .volume
                    .read(self.volume.place(old), self.volume.cluster as usize)?;
                self.volume.fill_now(&entries, n)?;
                self.copied.insert(old);
            } else {
                self.volume.fill(Source::Cluster(old), n);
            }
            self.claim(walk, n, link);
        }
        Ok(true)
    }

    /// Whether a cluster with no link of its own is still part of a file.
    fn is_part(&self, walk: &Walk, at: u32) -> Result<bool> {
        if !walk.is_dir {
            return Ok(true);
        }
        let slots = self.slots_at(self.volume.place(at), self.volume.cluster)?;
        Ok(match (walk.count, walk.id) {
            (0, 0) => self.holds_entries(&slots),
            (0, _) => has_dots(&slots) || self.holds_entries(&slots),
            _ => self.holds_entries(&slots) && slots.iter().any(|s| !s.is_free()),
        })
    }
    /// Take the links of a chain from the other table, as far as this one has none.
    fn adopt(&mut self, from: u32) {
        let mut at = from;
        while self.volume.link(at) == Link::Free {
            let Some(link) = self.volume.other_link(at) else {
                break;
            };
            match link {
                Link::Next(next) => {
                    self.volume.set(at, link);
                    at = next;
                }
                _ => {
                    self.volume.set(at, Link::End);
                    break;
                }
            }
        }
        self.repaired();
    }
    /// The next cluster of a chain that ends too early, from the other table.
    fn rest_elsewhere(&mut self, walk: &Walk, at: u32) -> Result<Option<u32>> {
        let has = (walk.count + 1) * u64::from(self.volume.cluster);
        let Some(Link::Next(next)) = self.volume.other_link(at).filter(|_| has < walk.size) else {
            return Ok(None);
        };
        let after = Walk {
            count: walk.count + 1,
            ..*walk
        };
        let is_free = self.volume.link(next) == Link::Free;
        if self.owners[next as usize] != 0
            || !self.is_part(&after, next)?
            || !is_free && self.is_named_here(next)
        {
            return Ok(None);
        }
        self.report(
            walk.id,
            "  Cluster chain ends too early. Taking the rest from the other FAT.",
        )?;
        self.volume.set(at, Link::Next(next));
        self.adopt(next);
        Ok(Some(next))
    }
    fn free_in_chain(&mut self, walk: &mut Walk, at: u32) -> Result<()> {
        let is_linked = matches!(self.volume.other_link(at), Some(Link::Next(_) | Link::End));
        let text = format!("  Contains a free cluster ({at}).");
        if is_linked && self.is_part(walk, at)? {
            self.report(
                walk.id,
                &format!("{text} Taking the rest from the other FAT."),
            )?;
            self.adopt(at);
            return Ok(());
        }
        self.is_cut = true;
        self.report(walk.id, &format!("{text} Assuming EOF."))?;
        let slots = self.slots_at(self.volume.place(at), self.volume.cluster)?;
        let is_text = (walk.count, walk.id) != (0, 0) && slots.iter().any(|s| !s.is_free());
        if is_text || self.is_part(walk, at)? {
            // The cluster may still have the text of the file.
            self.volume.set(at, Link::End);
            self.repaired();
            self.claim(walk, at, None);
            return Ok(());
        }
        if walk.id == 0 && walk.count == 0 {
            return Err(fail(1, "FAT32 root dir starts with a bad cluster!"));
        }
        self.cut(walk)
    }
    fn bad_in_chain(&mut self, walk: &mut Walk, at: u32) -> Result<()> {
        let text = format!("  Contains a cluster that is marked bad ({at}).");
        if let Some(link @ (Link::Next(_) | Link::End)) = self.volume.other_link(at) {
            self.report(walk.id, &format!("{text} Using its link in the other FAT."))?;
            self.volume.set(at, link);
            self.repaired();
            return Ok(());
        }
        self.is_cut = true;
        if walk.id == 0 && walk.count == 0 {
            // The boot sector says where the root directory begins.
            self.report(walk.id, &format!("{text} Clearing the mark."))?;
            self.volume.set(at, Link::End);
            self.repaired();
            self.claim(walk, at, None);
            return Ok(());
        }
        let is_part = self.volume.is_readable(at) && self.is_part(walk, at)?;
        let new = if is_part { self.take_free(1)? } else { None };
        let new = match new.and_then(|n| n.first().copied()) {
            Some(new) => new,
            None if is_part && !walk.is_dir => {
                let text = format!("{text}\n  There is no room for a copy. Leaving it.");
                self.report(walk.id, &text)?;
                self.is_damage_left = true;
                self.claim(walk, at, None);
                return Ok(());
            }
            None => {
                self.report(walk.id, &format!("{text} Assuming EOF."))?;
                return self.cut(walk);
            }
        };
        self.report(walk.id, &format!("{text} Copying it to a good one."))?;
        self.join(walk, Some(new))?;
        self.volume.set(new, Link::End);
        if walk.is_dir {
            let place = self.volume.place(at);
            let entries = self.volume.read(place, self.volume.cluster as usize)?;
            self.volume.fill_now(&entries, new)?;
        } else {
            self.volume.fill(Source::Cluster(at), new);
        }
        self.claim(walk, new, None);
        Ok(())
    }
    /// A cluster that the disk does not give out, which `-t` finds.
    fn unreadable(&mut self, walk: &mut Walk, at: u32) -> Result<()> {
        let text = format!("  Cluster {} ({at}) is unreadable.", walk.count);
        if walk.id == 0 && walk.count == 0 {
            return Err(fail(1, "FAT32 root dir starts with a bad cluster!"));
        }
        let next = match self.volume.link(at) {
            Link::Next(next) => Some(next),
            _ => None,
        };
        self.is_cut = true;
        if walk.is_dir {
            self.report(walk.id, &format!("{text} Skipping it."))?;
            self.join(walk, next)?;
            walk.at = next;
        } else {
            // What comes after it keeps its place in the file.
            let Some(new) = self.take_free(1)?.and_then(|n| n.first().copied()) else {
                self.report(walk.id, &format!("{text} Leaving it."))?;
                self.is_damage_left = true;
                self.claim(walk, at, next);
                return Ok(());
            };
            self.report(
                walk.id,
                &format!("{text} Putting an empty one in its place."),
            )?;
            self.join(walk, Some(new))?;
            self.volume.set(new, next.map_or(Link::End, Link::Next));
            self.volume.fill(Source::Zeros, new);
            self.claim(walk, new, next);
        }
        self.volume.set(at, Link::Bad);
        Ok(())
    }

    /// Whether the clusters of a directory hold entries, or text that took
    /// their place.
    fn contents(&mut self, id: u32) -> Result<Next> {
        let start = self.nodes[id as usize].start;
        if start == 0 {
            // Nothing is left of it.
            self.may_be_directory(id)?;
            return Ok(Next::File);
        }
        if self.owners[start as usize] != id + 1 {
            // It still shares its clusters.
            return Ok(Next::File);
        }
        let clusters = self.clusters(start);
        let mut holds = Vec::new();
        for (i, &n) in clusters.iter().enumerate() {
            let slots = self.slots_at(self.volume.place(n), self.volume.cluster)?;
            holds.push(self.holds_entries(&slots) || i == 0 && (id == 0 || has_dots(&slots)));
        }
        if !holds.contains(&true) {
            self.report(id, "  Does not hold directory entries.")?;
            let choices = ["Make it a file", "Keep it as a directory"];
            if self.ask.ask(("  Making it a file.", 1), &choices)? == 2 {
                return Ok(Next::File);
            }
            for &n in &clusters {
                self.owners[n as usize] = 0;
            }
            let bytes = clusters.len() as u64 * u64::from(self.volume.cluster);
            let node = &mut self.nodes[id as usize];
            node.attr &= !DIR_BIT;
            node.size = bytes.min(u32::MAX.into()) as u32;
            node.old_size = u32::MAX;
            self.save(id)?;
            return self.chain(id);
        }
        let mut from = 0;
        while let Some(first) = (from..holds.len()).find(|&i| !holds[i]) {
            let end = (first..holds.len())
                .find(|&i| holds[i])
                .unwrap_or(holds.len());
            from = end;
            let count = counted((end - first) as u64, "cluster");
            let place = clusters[first];
            self.report(
                id,
                &format!("  No directory entries in {count} from {first} ({place}) on."),
            )?;
            let choices = ["Take them out", "Leave them"];
            if self.ask.ask(("  Taking them out.", 1), &choices)? == 1 {
                // They keep their links, because they may be those of a file.
                for &n in &clusters[first..end] {
                    self.owners[n as usize] = 0;
                }
                let next = clusters.get(end).copied();
                if first == 0 {
                    self.nodes[id as usize].start = next.unwrap_or(0);
                    self.save(id)?;
                } else {
                    let link = next.map_or(Link::End, Link::Next);
                    self.volume.set(clusters[first - 1], link);
                    self.repaired();
                }
                self.is_cut = true;
            }
        }
        Ok(Next::File)
    }
}
