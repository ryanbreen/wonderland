//! A look at all files that changes nothing: which clusters they name, and how
//! much is wrong. It chooses between two tables, and keeps repairs and labels from
//! writing over text that a file names.
use super::{
    short::{self, Name, DOT, DOTS, END, FREE},
    tree::{start_of, Slot, DIR_BIT, LABEL_BIT, LONG},
    Check,
};
use crate::{
    names::{from_entry, CodePage},
    volume::{long, Link, Volume},
};
use std::{
    collections::{HashMap, HashSet},
    io::Result,
};

/// One bit for each cluster.
pub struct Bits(Vec<u64>);
impl Bits {
    pub fn new(count: u32) -> Self {
        Self(vec![0; count as usize / 64 + 1])
    }
    pub fn has(&self, n: u32) -> bool {
        self.0[n as usize / 64] >> (n % 64) & 1 != 0
    }
    /// Set a bit, and say whether it was not set before.
    pub fn add(&mut self, n: u32) -> bool {
        let is_new = !self.has(n);
        self.0[n as usize / 64] |= 1 << (n % 64);
        is_new
    }
}

/// What a look at all files finds.
pub struct Survey {
    /// The clusters that files and directories name.
    pub named: Bits,
    /// Those that files name.
    pub text: Bits,
    /// Those that a file has in the other table only, and too few in this one.
    pub elsewhere: Bits,
    /// Those that two directories name.
    twice: Bits,
    pub faults: u64,
    /// The clusters that files have too few, by their sizes.
    missing: u64,
    /// The files of more than one cluster with nothing wrong.
    whole: u64,
    /// Where the clusters of a file are told apart, those of the one being read. A chain that
    /// goes in a circle does not have as many as its size needs.
    apart: Option<HashSet<u32>>,
    /// The clusters that no file has. They count as faults too.
    lost: u64,
    /// A cluster of a directory that the disk does not give out. What it names is not
    /// known.
    pub unread: Option<u32>,
}
/// What tells whether the tables have entries of a width.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fit {
    /// How much is wrong.
    pub faults: u64,
    /// How much of that is wrong with files.
    pub in_files: u64,
    /// The files of more than one cluster with nothing wrong. By chance there are none.
    pub whole: u64,
}
impl Survey {
    /// Whether a cluster of a directory has the text of a file too, or the entries of
    /// another directory. Nothing may be written to it then.
    pub fn is_shared(&self, n: u32) -> bool {
        self.text.has(n) || self.twice.has(n)
    }
}

/// The directories that a survey went through.
struct Seen {
    read: Bits,
    /// Clusters behind a place where this check cut a directory.
    behind_cut: Bits,
}

/// What it takes to read the files of a volume.
pub struct Reader<'a> {
    pub volume: &'a Volume,
    pub page: &'a CodePage,
    /// The links of chains that a repair cut, as they were.
    pub cuts: &'a HashMap<u32, Link>,
}

/// Whether slots begin as those of a directory do.
pub fn has_dots(slots: &[Slot]) -> bool {
    slots.len() > 1
        && [(0, DOT), (1, DOTS)]
            .iter()
            .all(|&(i, name)| slots[i].name() == name && slots[i].raw[11] & DIR_BIT != 0)
}

impl Reader<'_> {
    pub fn slots_at(&self, pos: u64, len: u32) -> Result<Vec<Slot>> {
        let bytes = self.volume.read(pos, len as usize)?;
        let slots = bytes.chunks_exact(32).enumerate().map(|(i, chunk)| Slot {
            pos: pos + i as u64 * 32,
            raw: std::array::from_fn(|k| chunk[k]),
        });
        Ok(slots.collect())
    }
    pub fn is_broken(&self, name: &Name, strict: bool) -> bool {
        short::is_broken(&self.page.singles(from_entry(*name)), strict)
    }
    pub fn link_before_cut(&self, at: u32) -> Link {
        match self.cuts.get(&at) {
            Some(&link) => link,
            None => self.volume.link(at),
        }
    }

    /// Whether slots look like entries. Text of a file that took their place does not.
    /// None at all is no sign of either.
    pub fn holds_entries(&self, slots: &[Slot]) -> bool {
        let is_odd = |s: &&Slot| self.is_odd(s);
        let used = |slots: &'_ [Slot]| -> Vec<Slot> {
            let is_used = |s: &&Slot| s.raw[0] != FREE && s.raw != [0; 32];
            slots.iter().filter(is_used).copied().collect()
        };
        // Behind the end of a directory may be anything.
        let end = slots.iter().position(|s| s.raw[0] == END);
        let front = used(&slots[..end.unwrap_or(slots.len())]);
        let is_impossible = |s: &Slot| self.is_impossible(s);
        // Some may be damaged. Of text, a few at most look right.
        let fits = |found: &[Slot]| {
            let bad = found
                .iter()
                .filter(|s| is_odd(s) || is_impossible(s) != (false, false))
                .count();
            let is_one = |s: &Slot| !is_odd(&s) && is_impossible(s) != (true, true);
            bad * 3 <= found.len() * 2 || matches!(found, [one] if is_one(one))
        };
        !front.is_empty() && fits(&front) || fits(&used(slots))
    }

    fn is_odd(&self, slot: &Slot) -> bool {
        match slot.raw[11] {
            LONG => {
                let part = slot.raw[0] & 0x3f;
                !(1..=20).contains(&part) || slot.raw[12] != 0 || slot.raw[26] != 0
            }
            attr => {
                let is_label = attr & (LABEL_BIT | DIR_BIT) == LABEL_BIT;
                let is_named = is_label || matches!(slot.name(), DOT | DOTS);
                attr & 0xc0 != 0 || !is_named && self.is_broken(&slot.name(), false)
            }
        }
    }
    /// Whether an entry begins where no cluster is, and whether it has a size that a
    /// directory has not.
    fn is_impossible(&self, slot: &Slot) -> (bool, bool) {
        let start = start_of(&slot.raw, self.volume.width);
        let has_size = long(&slot.raw, 28) != 0;
        let has_place = start == 0 || self.volume.has(start);
        match slot.is_long() {
            true => (false, false),
            false => (!has_place, slot.raw[11] & DIR_BIT != 0 && has_size),
        }
    }
    /// The slots of a cluster that are entries, and whether it looks like one of a
    /// directory. If not, some may still be entries for certain. The boot sector says where
    /// the root directory begins, so all there are.
    pub fn entries(&self, mut slots: Vec<Slot>) -> (Vec<Slot>, bool) {
        let is_sound = self.holds_entries(&slots) || has_dots(&slots);
        let root = self.volume.root_cluster();
        let cluster = slots.first().and_then(|s| self.volume.cluster_at(s.pos));
        if !is_sound && cluster != Some(root) {
            slots.retain(|s| self.is_entry(s));
        }
        (slots, is_sound)
    }
    fn is_entry(&self, slot: &Slot) -> bool {
        let start = start_of(&slot.raw, self.volume.width);
        if slot.is_free() || slot.is_long() {
            return false;
        }
        if slot.raw[11] & DIR_BIT == 0 || !self.volume.has(start) {
            return !self.is_odd(slot) && self.is_impossible(slot) == (false, false);
        }
        let first = self.slots_at(self.volume.place(start), self.volume.cluster);
        first.is_ok_and(|slots| has_dots(&slots))
    }

    /// The clusters that files name in the table in use, and the count of
    /// what is wrong. A link that leaves the volume ends a file.
    pub fn survey(&self) -> Survey {
        self.look(None)
    }
    fn look(&self, apart: Option<HashSet<u32>>) -> Survey {
        let volume = self.volume;
        let new = || Bits::new(volume.count + 2);
        let mut found = Survey {
            named: new(),
            text: new(),
            elsewhere: new(),
            twice: new(),
            faults: 0,
            missing: 0,
            whole: 0,
            apart,
            lost: 0,
            unread: None,
        };
        let mut seen = Seen {
            read: new(),
            behind_cut: new(),
        };
        let mut dirs = Vec::new();
        let mut root = Vec::new();
        match volume.root_cluster() {
            0 => root.extend(self.slots_at(volume.root, volume.root_entries * 32)),
            start => dirs.push(start),
        }
        loop {
            let slots: Vec<Slot> = match (root.pop(), dirs.pop()) {
                (Some(slots), start) => {
                    dirs.extend(start);
                    slots
                }
                (None, Some(start)) => {
                    let mut slots = Vec::new();
                    for cluster in self.trace_directory(start, &mut found, &mut seen) {
                        match self.slots_at(volume.place(cluster), volume.cluster) {
                            Ok(more) => {
                                let (more, is_sound) = self.entries(more);
                                found.faults += u64::from(!is_sound);
                                slots.extend(more);
                            }
                            Err(_) => {
                                found.faults += 1;
                                found.unread = Some(cluster);
                            }
                        }
                    }
                    slots
                }
                (None, None) => break,
            };
            for slot in slots.iter().filter(|s| !s.is_free() && !s.is_long()) {
                if matches!(slot.name(), DOT | DOTS) {
                    continue;
                }
                let start = start_of(&slot.raw, volume.width);
                if slot.raw[11] & DIR_BIT != 0 {
                    if volume.has(start) && !seen.read.has(start) {
                        dirs.push(start);
                    } else {
                        found.faults += 1;
                        self.mark_twice(start, &mut found);
                    }
                } else if start != 0 || long(&slot.raw, 28) != 0 {
                    self.trace_file(start, long(&slot.raw, 28), &mut found);
                }
            }
        }
        // Lost clusters count too, but one for each chain: a file that was
        // deleted leaves one behind in the older table.
        let is_lost = |n: u32| !found.named.has(n) && volume.link(n) == Link::End;
        found.lost = (2..volume.count + 2).filter(|&n| is_lost(n)).count() as u64;
        found.faults += found.lost;
        found
    }
    /// Follow the chain of a file as far as its size goes.
    fn trace_file(&self, start: u32, size: u32, found: &mut Survey) {
        let need = size.div_ceil(self.volume.cluster);
        let before = found.faults;
        if let Some(apart) = &mut found.apart {
            apart.clear();
        }
        if !self.volume.has(start) {
            found.faults += 1;
            return;
        }
        // Where a repair changed a link, the file may go on both ways.
        let mut ways = vec![(start, 0)];
        let mut forks = HashSet::new();
        let mut is_shared = false;
        let mut longest = 0;
        while let Some((mut at, mut count)) = ways.pop() {
            loop {
                if count == need {
                    // The rest is behind the size.
                    found.faults += 1;
                    break;
                }
                if !found.named.add(at) {
                    found.faults += u64::from(!is_shared);
                    is_shared = true;
                    // Another file has this part, but maybe not the rest.
                    if count > self.volume.count {
                        break;
                    }
                }
                found.text.add(at);
                if let Some(apart) = &mut found.apart {
                    apart.insert(at);
                }
                count += 1;
                let now = self.volume.link(at);
                let mut link = self.link_before_cut(at);
                match now {
                    Link::Next(next) if link != now && forks.insert(at) => {
                        ways.push((next, count));
                    }
                    _ => {}
                }
                if link == Link::Bad {
                    // What comes after it, the other table may know.
                    found.faults += 1;
                    link = self.volume.other_link(at).unwrap_or(link);
                }
                match link {
                    Link::Next(next) => at = next,
                    Link::End | Link::Bad => break,
                    _ => {
                        found.faults += 1;
                        break;
                    }
                }
            }
            longest = longest.max(count);
        }
        let own = found.apart.as_ref().map_or(longest, |a| a.len() as u32);
        found.missing += u64::from(need.saturating_sub(own));
        if longest >= need {
            found.whole += u64::from(need > 1 && found.faults == before);
            return;
        }
        found.faults += 1;
        let mut at = start;
        for _ in 0..need.min(self.volume.count) {
            match self.volume.link_in_other(at) {
                Some(Link::Next(next)) => at = next,
                _ => break,
            }
            if !found.text.has(at) {
                found.elsewhere.add(at);
            }
        }
    }
    /// The clusters of a directory, which has no size, up to one that was read before.
    fn trace_directory(&self, start: u32, found: &mut Survey, seen: &mut Seen) -> Vec<u32> {
        let mut clusters = Vec::new();
        if !self.volume.has(start) {
            found.faults += 1;
            return clusters;
        }
        let mut mine = HashSet::new();
        let mut at = start;
        let mut is_shared = false;
        // Where a repair changed a link, the directory does not have the rest any more, but
        // another file may have gone this way.
        let mut behind = Vec::new();
        loop {
            if !found.named.add(at) {
                found.faults += u64::from(!is_shared);
                is_shared = true;
            }
            if seen.read.add(at) {
                mine.insert(at);
                if !seen.behind_cut.has(at) {
                    clusters.push(at);
                }
            } else {
                if !mine.contains(&at) {
                    self.mark_twice(at, found);
                }
                break;
            }
            let link = self.volume.link(at);
            if let Some(Link::Next(next)) = self.cuts.get(&at).filter(|&&old| old != link) {
                behind.push(*next);
            }
            match link {
                Link::Next(next) => at = next,
                Link::End => break,
                _ => {
                    found.faults += 1;
                    break;
                }
            }
        }
        while let Some(at) = behind.pop() {
            if seen.read.has(at) || !seen.behind_cut.add(at) {
                continue;
            }
            found.named.add(at);
            clusters.push(at);
            for link in [self.volume.link(at), self.link_before_cut(at)] {
                if let Link::Next(next) = link {
                    behind.push(next);
                }
            }
        }
        clusters
    }
    /// Note the clusters that a second directory has, from here to the end.
    fn mark_twice(&self, start: u32, found: &mut Survey) {
        let mut at = start;
        while self.volume.has(at) && found.twice.add(at) {
            match self.volume.link(at) {
                Link::Next(next) => at = next,
                _ => break,
            }
        }
    }
    /// How well the tables fit the width in use. Unlike in a survey, each cluster counts that
    /// no file has, or that one lacks: with the wrong width, there are more.
    pub fn fit(&self) -> Fit {
        let found = self.look(Some(HashSet::new()));
        let is_odd = |n: u32| {
            !found.named.has(n)
                && !matches!(self.volume.link(n), Link::Free | Link::Bad | Link::End)
        };
        let has_begin = self.volume.link(1) == Link::End;
        let odd = (2..self.volume.count + 2).filter(|&n| is_odd(n)).count();
        Fit {
            faults: found.faults + found.missing + odd as u64 + u64::from(!has_begin),
            in_files: found.faults - found.lost + found.missing,
            whole: found.whole,
        }
    }
}

impl Check<'_> {
    pub fn reader(&self) -> Reader<'_> {
        Reader {
            volume: &self.volume,
            page: &self.set.page,
            cuts: &self.cuts,
        }
    }
    pub fn survey(&self) -> Survey {
        self.reader().survey()
    }
    pub fn holds_entries(&self, slots: &[Slot]) -> bool {
        self.reader().holds_entries(slots)
    }

    /// The first of some clusters that something else names too.
    pub fn first_shared(&mut self, clusters: &[u32]) -> Option<u32> {
        let find = |found: &Survey| clusters.iter().copied().find(|&n| found.is_shared(n));
        if let Some(found) = &self.claims {
            // What was shared may be so no longer. The other way around does not happen.
            find(found)?;
        }
        let found = self.survey();
        let shared = find(&found);
        self.claims = Some(found);
        shared
    }

    /// The clusters that files name, for a repair that needs free ones.
    pub fn named(&mut self) -> Result<&Bits> {
        if self.named.is_none() {
            let mut named = self.survey().named;
            if self.volume.other.is_some() {
                // What a file has in the other table only may be its text too.
                self.volume.swap_tables();
                let other = self.survey();
                self.volume.swap_tables();
                for (a, b) in named.0.iter_mut().zip(other.named.0) {
                    *a |= b;
                }
                self.other_text = Some(other.text);
            }
            self.named = Some(named);
        }
        self.named
            .as_ref()
            .ok_or_else(|| std::io::Error::other("no survey"))
    }
    /// Whether a file names a cluster in the table in use.
    pub fn is_named_here(&mut self, cluster: u32) -> bool {
        if self.named_here.is_none() {
            self.named_here = Some(self.survey().named);
        }
        self.named_here.as_ref().is_some_and(|n| n.has(cluster))
    }
    /// Whether a file named a cluster when the check began, or named it in the other
    /// table and has too few in this one.
    pub fn is_text(&mut self, cluster: u32) -> bool {
        if self.text.is_none() {
            let mut found = self.survey();
            for (a, b) in found.text.0.iter_mut().zip(found.elsewhere.0) {
                *a |= b;
            }
            self.text = Some(found.text);
        }
        self.text.as_ref().is_some_and(|text| text.has(cluster))
    }
    pub fn has_room(&mut self) -> Result<bool> {
        let Some(free) = self.take_free(1)? else {
            return Ok(false);
        };
        self.cursor = free[0];
        Ok(true)
    }
    /// Free clusters for a repair, or `None` if there are not that many.
    pub fn take_free(&mut self, count: usize) -> Result<Option<Vec<u32>>> {
        self.named()?;
        let mut found = Vec::new();
        let last = self.volume.count + 1;
        let mut at = self.cursor;
        while found.len() < count && at <= last {
            let is_named = self.named.as_ref().is_some_and(|n| n.has(at));
            if self.volume.link(at) == Link::Free
                && !is_named
                && !self.freed.has(at)
                && (!self.set.test || self.volume.is_readable(at))
            {
                found.push(at);
            }
            at += 1;
        }
        if found.len() < count {
            return Ok(None);
        }
        self.cursor = at;
        Ok(Some(found))
    }
}
