//! The clusters of one file: its chain in the table against its size, and
//! against the chains of the files before it.
use super::{
    counted,
    survey::has_dots,
    tree::{start_of, Slot, DIR_BIT, DIR_SLOTS},
    Check,
};
use crate::volume::{fail, Link, Source};
use std::{collections::HashSet, io::Result};

const BAD_ROOT: &str = "FAT32 root dir starts with a bad cluster!";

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
    /// The bytes that the entry says. Nothing says it of a directory.
    size: u64,
    last: Option<u32>,
    count: u64,
    at: Option<u32>,
    /// Clusters that the walk left out. A circle of them would have no end.
    left: HashSet<u32>,
}

/// What the last walk over clusters without entries found. It is the same from each of
/// them, as long as nothing was changed.
#[derive(Default)]
pub struct Empty {
    when: (u64, usize),
    passed: HashSet<u32>,
    has_entries: bool,
}

impl Check<'_> {
    pub fn chain(&mut self, id: u32) -> Result<Next> {
        let node = &mut self.nodes[id as usize];
        let is_dir = node.is_dir();
        let has_size = is_dir && std::mem::take(&mut node.size) != 0;
        if has_size {
            self.report(id, "  Directory has non-zero size. Fixing it.")?;
        }
        if is_dir && id != 0 && !self.may_be_directory(id)? {
            return Ok(Next::File);
        }
        let node = &self.nodes[id as usize];
        let mut walk = Walk {
            id,
            is_dir,
            size: if is_dir { u64::MAX } else { node.size.into() },
            last: None,
            count: 0,
            at: (node.start != 0).then_some(node.start),
            left: HashSet::new(),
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
                let text = format!(
                    "  File size is {size} bytes, cluster chain length is > {has} bytes.\n  \
                     Truncating file to {size} bytes."
                );
                self.report(id, &text)?;
                self.cut(&mut walk)?;
                self.is_cut = true;
            } else if owner != 0 {
                if self.shared(owner - 1, &mut walk, at)? == Next::Restart {
                    return Ok(Next::Restart);
                }
            } else if self.set.test && !self.volume.is_readable(at) {
                self.unreadable(&mut walk, at)?;
            } else if is_dir && self.has_to_leave(&walk, at)? {
                self.part_from_file(&mut walk, at)?;
            } else if self.volume.link(at) == Link::Bad {
                self.bad_in_chain(&mut walk, at)?;
            } else {
                match self.volume.link(at) {
                    Link::Next(next) => self.claim(&mut walk, at, Some(next)),
                    Link::End | Link::Outside(_) | Link::Bad => {
                        let next = self.rest_elsewhere(&walk, at)?;
                        self.claim(&mut walk, at, next);
                    }
                    Link::Free => self.free_in_chain(&mut walk, at)?,
                }
            }
        }
        let has = walk.count * bytes;
        if is_dir {
            // By now the chain is its own, so that the entry may be too.
            if has_size {
                self.save(id)?;
            }
            if has / 32 > DIR_SLOTS as u64 {
                // Behind the limit are names of files, which others may still read.
                self.report(
                    id,
                    &format!("  Directory has more than {DIR_SLOTS} entries. Leaving them."),
                )?;
                self.is_damage_left = true;
            }
            return self.contents(id);
        }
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
    /// Let a chain go on with another cluster, or end. The result is `false` if the entry
    /// of the file would have to say so, and cannot be changed.
    fn join(&mut self, walk: &Walk, next: Option<u32>) -> Result<bool> {
        match walk.last {
            Some(last) => {
                self.repaired();
                // Another file may have gone this way before the cut.
                let old = self.volume.link(last);
                self.cuts.entry(last).or_insert(old);
                self.volume.set(last, next.map_or(Link::End, Link::Next));
                Ok(true)
            }
            None => {
                self.nodes[walk.id as usize].start = next.unwrap_or(0);
                self.save(walk.id)
            }
        }
    }
    fn cut(&mut self, walk: &mut Walk) -> Result<bool> {
        walk.at = None;
        self.join(walk, None)
    }
    pub fn link_before_cut(&self, at: u32) -> Link {
        self.reader().link_before_cut(at)
    }

    /// Whether a directory has no right to a cluster: another one has a copy of the entries
    /// in it, or it is one of a file.
    fn has_to_leave(&mut self, walk: &Walk, at: u32) -> Result<bool> {
        let is_text = self.to_move.contains(&at) || !self.is_own(walk, at)?;
        Ok(self.copied.contains(&at) || is_text && self.is_text(at))
    }
    /// The slots of a cluster. With `-t`, one that the disk does not give out is as an empty
    /// one, until the walk comes to it.
    fn entries_at(&self, at: u32) -> Result<Vec<Slot>> {
        match self.slots_at(self.volume.place(at), self.volume.cluster) {
            Err(_) if self.set.test => Ok(Vec::new()),
            slots => slots,
        }
    }
    /// Whether a cluster of a directory shows that it is the directory's.
    fn is_own(&self, walk: &Walk, at: u32) -> Result<bool> {
        if walk.id == 0 && walk.count == 0 {
            return Ok(true);
        }
        if walk.count != 0 {
            return self.has_entries(at);
        }
        let slots = self.entries_at(at)?;
        Ok(has_dots(&slots) && start_of(&slots[0].raw, self.volume.width) == at)
    }
    /// Whether a cluster has entries of a directory, or is empty in front of one that has
    /// some.
    fn has_entries(&self, from: u32) -> Result<bool> {
        let when = (self.volume.edits, self.cuts.len());
        {
            let last = self.empty.borrow();
            if last.when == when && last.passed.contains(&from) {
                return Ok(last.has_entries);
            }
        }
        let mut passed = HashSet::new();
        let mut has_entries = false;
        let mut at = from;
        while self.volume.has(at) && passed.insert(at) {
            let slots = self.entries_at(at)?;
            if !self.holds_entries(&slots) {
                break;
            }
            if slots.iter().any(|s| !s.is_free()) {
                has_entries = true;
                break;
            }
            match self.link_before_cut(at) {
                Link::Next(next) => at = next,
                _ => break,
            }
        }
        *self.empty.borrow_mut() = Empty {
            when,
            passed,
            has_entries,
        };
        Ok(has_entries)
    }
    /// A cluster that a directory names, and a file too. New entries in it would be
    /// written over the text of the file.
    fn part_from_file(&mut self, walk: &mut Walk, at: u32) -> Result<()> {
        let text = format!("  Cluster {at} belongs to another file.");
        self.is_cut = true;
        if !self.copied.contains(&at) && self.is_part(walk, at)? {
            self.report(walk.id, &format!("{text} Giving it its own copy."))?;
            let Some(why) = self.copy_shared(walk, at)? else {
                return Ok(());
            };
            if self.has_entries(at)? {
                self.is_damage_left = true;
                self.ask.say(&format!("  {why} Leaving them shared."))?;
                self.claim(walk, at, self.next_of(at));
                return Ok(());
            }
            self.ask.say(&format!("  {why}"))?;
        } else {
            self.report(walk.id, &text)?;
        }
        self.let_go(walk, at)
    }
    /// End a directory in front of the text of a file, or go on behind it if there are more
    /// entries.
    fn let_go(&mut self, walk: &mut Walk, from: u32) -> Result<()> {
        self.is_cut = true;
        walk.left.insert(from);
        let mut at = self.next_of(from);
        while let Some(n) = at.filter(|&n| walk.left.insert(n)) {
            if !self.copied.contains(&n) && self.has_entries(n)? {
                self.ask
                    .say(&format!("  Going on with the entries in cluster {n}."))?;
                walk.at = if self.join(walk, at)? { at } else { None };
                return Ok(());
            }
            at = self.next_of(n);
        }
        let has = walk.count * u64::from(self.volume.cluster);
        self.ask.say(&format!("  Truncating it to {has} bytes."))?;
        self.cut(walk)?;
        Ok(())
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
            (false, 1..) if is_text => {
                match self
                    .ask
                    .ask(("  The first is no directory.", 2), &[&one, &two])?
                {
                    1 => 1,
                    _ => {
                        self.let_go(walk, at)?;
                        return Ok(Next::File);
                    }
                }
            }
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
                    left: HashSet::new(),
                };
                if !self.cut(&mut other)? {
                    self.pass_by(walk, at)?;
                    return Ok(Next::File);
                }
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
            _ => {
                let Some(why) = self.copy_shared(walk, at)? else {
                    return Ok(Next::File);
                };
                if walk.is_dir && !self.has_entries(at)? {
                    // It is text of the file.
                    self.ask.say(&format!("  {why}"))?;
                    self.let_go(walk, at)?;
                } else {
                    self.ask.say(&format!("  {why} Leaving them shared."))?;
                    self.pass_by(walk, at)?;
                }
                Ok(Next::File)
            }
        }
    }
    /// Leave the clusters shared that another file has too, from here to the end or to
    /// one that no file has yet. The walk of a file goes on there. That of a directory
    /// ends, and nothing is written to its entries.
    fn pass_by(&mut self, walk: &mut Walk, at: u32) -> Result<()> {
        self.is_damage_left = true;
        if walk.is_dir {
            walk.at = None;
            return Ok(());
        }
        let (from, rest) = self.shared_part(walk, at);
        walk.at = rest;
        let Some(&last) = from.last() else {
            return Ok(());
        };
        walk.last = Some(last);
        walk.count += from.len() as u64;
        for &n in from.iter().filter(|&&n| n != last || rest.is_some()) {
            // The other file may end here, but this one does not.
            if let Some(link) = self.cuts.remove(&n) {
                self.volume.set(n, link);
            }
        }
        Ok(())
    }
    /// The clusters that another file has too, and the first one behind them. Of a
    /// directory, each one is looked at by itself.
    fn shared_part(&self, walk: &Walk, at: u32) -> (Vec<u32>, Option<u32>) {
        let bytes = u64::from(self.volume.cluster);
        let need = walk.size.div_ceil(bytes) - walk.count;
        let mut from = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Some(at);
        let mut rest = None;
        while let Some(n) = next.filter(|&n| (from.len() as u64) < need && seen.insert(n)) {
            let ends = match walk.is_dir {
                true => !from.is_empty(),
                false => self.owners[n as usize] == 0,
            };
            if ends {
                rest = Some(n);
                break;
            }
            from.push(n);
            next = match self.link_before_cut(n) {
                Link::Next(n) => Some(n),
                _ => None,
            };
        }
        (from, rest)
    }
    /// Give a file its own copy of them. The result is why that cannot be, or `None` if it
    /// was done.
    fn copy_shared(&mut self, walk: &mut Walk, at: u32) -> Result<Option<&'static str>> {
        let (from, rest) = self.shared_part(walk, at);
        let Some(new) = self.take_free(from.len())? else {
            return Ok(Some("There is no room for a copy."));
        };
        // The copy is there before something names it, so that what it names is known.
        let link = |i: usize| new.get(i + 1).copied().or(rest);
        for (i, (&old, &n)) in from.iter().zip(&new).enumerate() {
            self.volume.set(n, link(i).map_or(Link::End, Link::Next));
            if walk.is_dir {
                self.copy_entries(old, n)?;
            }
        }
        if !self.join(walk, new.first().copied())? {
            new.iter().for_each(|&n| self.volume.set(n, Link::Free));
            return Ok(Some("Nothing could name a copy."));
        }
        for (i, (&old, &n)) in from.iter().zip(&new).enumerate() {
            if walk.is_dir {
                self.copied.insert(old);
            } else {
                self.volume.fill(Source::Cluster(old), n);
            }
            self.claim(walk, n, link(i));
        }
        Ok(None)
    }
    fn copy_entries(&mut self, from: u32, to: u32) -> Result<()> {
        let place = self.volume.place(from);
        let entries = self.volume.read(place, self.volume.cluster as usize)?;
        self.volume.fill_now(&entries, to)
    }

    /// Whether a cluster with no link of its own is still part of a file.
    fn is_part(&self, walk: &Walk, at: u32) -> Result<bool> {
        if !walk.is_dir {
            return Ok(true);
        }
        if walk.count != 0 {
            return self.has_entries(at);
        }
        let slots = self.entries_at(at)?;
        Ok(self.holds_entries(&slots) || walk.id != 0 && has_dots(&slots))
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
        let is_free = self.volume.link(next) == Link::Free;
        if self.owners[next as usize] != 0
            || walk.is_dir && !self.has_entries(next)?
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
        let slots = self.entries_at(at)?;
        let is_text = (walk.count, walk.id) != (0, 0) && slots.iter().any(|s| !s.is_free());
        if is_text || self.is_part(walk, at)? {
            // The cluster may still have the text of the file.
            self.volume.set(at, Link::End);
            self.repaired();
            self.claim(walk, at, None);
            return Ok(());
        }
        if walk.id == 0 && walk.count == 0 {
            return Err(fail(1, BAD_ROOT));
        }
        self.cut(walk)?;
        Ok(())
    }
    /// The next cluster of a chain. Of one that is marked bad, the other table may know it.
    pub fn next_of(&self, at: u32) -> Option<u32> {
        let link = match self.link_before_cut(at) {
            Link::Bad => self.volume.other_link(at)?,
            link => link,
        };
        match link {
            Link::Next(next) => Some(next),
            _ => None,
        }
    }
    /// A cluster that is marked bad. It keeps its mark: a good one takes its place.
    fn bad_in_chain(&mut self, walk: &mut Walk, at: u32) -> Result<()> {
        let text = format!("  Contains a cluster that is marked bad ({at}).");
        self.is_cut = true;
        let next = self.next_of(at);
        let is_readable = self.volume.is_readable(at);
        let is_part = is_readable && (self.is_own(walk, at)? || self.is_part(walk, at)?);
        // An empty one keeps the place of what comes after it in a file.
        let is_gap = !is_readable && !walk.is_dir && next.is_some();
        let new = match is_part || is_gap {
            true => self.take_free(1)?.and_then(|n| n.first().copied()),
            false => None,
        };
        if let Some(new) = new {
            let how = if is_part {
                "Copying it to a good one."
            } else {
                "Putting an empty one in its place."
            };
            self.report(walk.id, &format!("{text} {how}"))?;
            self.volume.set(new, next.map_or(Link::End, Link::Next));
            if walk.is_dir {
                self.copy_entries(at, new)?;
            }
            if self.join(walk, Some(new))? {
                if !is_part {
                    self.volume.fill(Source::Zeros, new);
                } else if walk.is_dir {
                    self.copied.insert(at);
                } else {
                    self.volume.fill(Source::Cluster(at), new);
                }
                self.volume.set(at, Link::Bad);
                self.saved.insert(at);
                self.claim(walk, new, next);
                return Ok(());
            }
            self.volume.set(new, Link::Free);
            // It is still where it was, and a file in it may be what keeps its entry.
            self.nodes[walk.id as usize].is_gone = false;
        }
        if is_part || is_gap {
            let why = match new {
                Some(_) => "  Leaving it.",
                None => "  There is no room for a copy. Leaving it.",
            };
            self.report(walk.id, &format!("{text}\n{why}"))?;
            self.is_damage_left = true;
            self.claim(walk, at, None);
        } else if walk.id == 0 && walk.count == 0 {
            return Err(fail(1, BAD_ROOT));
        } else {
            if is_readable && self.saved.insert(at) {
                let slots = self.entries_at(at)?;
                if !self.holds_entries(&slots) {
                    // It is text of a file.
                    self.stranded.push(at);
                }
            }
            walk.left.insert(at);
            let next = next.filter(|n| !walk.left.contains(n));
            if next.is_some() {
                self.report(walk.id, &format!("{text} Skipping it."))?;
                walk.at = if self.join(walk, next)? { next } else { None };
            } else {
                self.report(walk.id, &format!("{text} Assuming EOF."))?;
                self.cut(walk)?;
            }
        }
        Ok(())
    }
    /// A cluster that the disk does not give out, which `-t` finds.
    fn unreadable(&mut self, walk: &mut Walk, at: u32) -> Result<()> {
        let text = format!("  Cluster {} ({at}) is unreadable.", walk.count);
        if walk.id == 0 && walk.count == 0 {
            return Err(fail(1, BAD_ROOT));
        }
        walk.left.insert(at);
        let next = self.next_of(at).filter(|n| !walk.left.contains(n));
        self.is_cut = true;
        if walk.is_dir {
            self.report(walk.id, &format!("{text} Skipping it."))?;
            if !self.join(walk, next)? {
                walk.at = None;
                return Ok(());
            }
            walk.at = next;
        } else {
            // What comes after it keeps its place in the file.
            let Some(new) = self.take_free(1)?.and_then(|n| n.first().copied()) else {
                self.report(walk.id, &format!("{text} Leaving it."))?;
                self.leave_unreadable(walk, at, next);
                return Ok(());
            };
            self.report(
                walk.id,
                &format!("{text} Putting an empty one in its place."),
            )?;
            self.volume.set(new, next.map_or(Link::End, Link::Next));
            if !self.join(walk, Some(new))? {
                self.volume.set(new, Link::Free);
                self.leave_unreadable(walk, at, next);
                return Ok(());
            }
            self.volume.fill(Source::Zeros, new);
            self.claim(walk, new, next);
        }
        // Another file may go this way too.
        let old = self.volume.link(at);
        if old != Link::Bad {
            self.cuts.entry(at).or_insert(old);
        }
        self.volume.set(at, Link::Bad);
        Ok(())
    }
    /// Without a good cluster in its place, a file keeps one that is unreadable, and what
    /// comes after it. A mark that was there before this check stays, and ends the file.
    fn leave_unreadable(&mut self, walk: &mut Walk, at: u32, next: Option<u32>) {
        self.is_damage_left = true;
        let is_marked = self.volume.link(at) == Link::Bad;
        if let Some(old) = self.cuts.remove(&at).filter(|_| is_marked) {
            self.volume.set(at, old);
        }
        let ends = self.volume.link(at) == Link::Bad;
        self.claim(walk, at, next.filter(|_| !ends));
    }

    /// Whether the clusters of a directory hold entries, or text that took
    /// their place.
    fn contents(&mut self, id: u32) -> Result<Next> {
        let node = &self.nodes[id as usize];
        let start = node.start;
        if node.is_gone {
            return Ok(Next::File);
        }
        if start == 0 {
            // Nothing is left of it.
            self.may_be_directory(id)?;
            return Ok(Next::File);
        }
        if !self.volume.has(start) || self.owners[start as usize] != id + 1 {
            // It still shares its clusters, or its entry could not be changed.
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
            let bytes = clusters.len() as u64 * u64::from(self.volume.cluster);
            let node = &mut self.nodes[id as usize];
            node.attr &= !DIR_BIT;
            node.size = bytes.min(u32::MAX.into()) as u32;
            node.old_size = u32::MAX;
            if !self.save(id)? {
                return Ok(Next::File);
            }
            for &n in &clusters {
                self.owners[n as usize] = 0;
            }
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
                let next = clusters.get(end).copied();
                if first == 0 {
                    self.nodes[id as usize].start = next.unwrap_or(0);
                    if !self.save(id)? {
                        return Ok(Next::File);
                    }
                } else {
                    let link = next.map_or(Link::End, Link::Next);
                    self.volume.set(clusters[first - 1], link);
                    self.repaired();
                }
                // They keep their links, because they may be those of a file.
                for &n in &clusters[first..end] {
                    self.owners[n as usize] = 0;
                }
                self.is_cut = true;
            }
        }
        Ok(Next::File)
    }
}
