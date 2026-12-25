//! A look at all files that changes nothing: which clusters they name, and how
//! much is wrong. It chooses between two tables, and keeps repairs from
//! writing over text that a file names.
use super::{
    short::{DOT, DOTS, END, FREE},
    tree::{start_of, Slot, DIR_BIT, DIR_BYTES, LABEL_BIT, LONG},
    Check,
};
use crate::volume::{long, Link};
use std::io::Result;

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
    /// The clusters that files and directories name, and those that files do.
    pub named: Bits,
    pub text: Bits,
    pub faults: u64,
}

/// Whether slots begin as those of a directory do.
pub fn has_dots(slots: &[Slot]) -> bool {
    slots.len() > 1
        && [(0, DOT), (1, DOTS)]
            .iter()
            .all(|&(i, name)| slots[i].name() == name && slots[i].raw[11] & DIR_BIT != 0)
}

impl Check<'_> {
    /// Whether slots look like entries. Text of a file that took their place does not.
    /// None at all is no sign of either.
    pub fn holds_entries(&self, slots: &[Slot]) -> bool {
        let is_odd = |s: &&Slot| match s.raw[11] {
            LONG => !(1..=20).contains(&(s.raw[0] & 0x3f)) || s.raw[12] != 0 || s.raw[26] != 0,
            attr => {
                let is_label = attr & (LABEL_BIT | DIR_BIT) == LABEL_BIT;
                let is_named = is_label || matches!(s.name(), DOT | DOTS);
                attr & 0xc0 != 0 || !is_named && self.is_broken(&s.name(), false)
            }
        };
        let used = |slots: &'_ [Slot]| -> Vec<Slot> {
            let is_used = |s: &&Slot| s.raw[0] != FREE && s.raw != [0; 32];
            slots.iter().filter(is_used).copied().collect()
        };
        // Behind the end of a directory may be anything.
        let end = slots.iter().position(|s| s.raw[0] == END);
        let front = used(&slots[..end.unwrap_or(slots.len())]);
        let is_impossible = |s: &Slot| {
            let start = start_of(&s.raw, self.volume.width);
            let has_size = long(&s.raw, 28) != 0;
            let has_place = start == 0 || self.volume.has(start);
            match s.is_long() {
                true => (false, false),
                false => (!has_place, s.raw[11] & DIR_BIT != 0 && has_size),
            }
        };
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

    /// The clusters that files name in the table in use, and the count of
    /// what is wrong. A link that leaves the volume ends a file.
    pub fn survey(&self) -> Survey {
        let volume = &self.volume;
        let mut named = Bits::new(volume.count + 2);
        let mut text = Bits::new(volume.count + 2);
        // Those of directories, which a file may name too.
        let mut read = Bits::new(volume.count + 2);
        let mut faults = 0;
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
                    let (clusters, wrong) = self.trace(start, None, &mut read, &mut named);
                    faults += wrong;
                    let mut slots = Vec::new();
                    for cluster in clusters {
                        match self.slots_at(volume.place(cluster), volume.cluster) {
                            Ok(more) if self.holds_entries(&more) || has_dots(&more) => {
                                slots.extend(more);
                            }
                            _ => faults += 1,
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
                    if volume.has(start) && !read.has(start) {
                        dirs.push(start);
                    } else {
                        faults += 1;
                    }
                } else if start != 0 || long(&slot.raw, 28) != 0 {
                    let size = long(&slot.raw, 28);
                    faults += self.trace(start, Some(size), &mut text, &mut named).1;
                }
            }
        }
        // Lost clusters count too, but one for each chain: a file that was
        // deleted leaves one behind in the older table.
        let is_lost = |n: u32| !named.has(n) && volume.link(n) == Link::End;
        faults += (2..volume.count + 2).filter(|&n| is_lost(n)).count() as u64;
        Survey {
            named,
            text,
            faults,
        }
    }
    /// Follow a chain: that of a file as far as its size goes, and that of a
    /// directory, which has no size, up to a cluster that was read before.
    /// `seen` gets the clusters of the files, or of the directories.
    fn trace(
        &self,
        start: u32,
        size: Option<u32>,
        seen: &mut Bits,
        named: &mut Bits,
    ) -> (Vec<u32>, u64) {
        let need = size
            .map_or(DIR_BYTES, u64::from)
            .div_ceil(self.volume.cluster.into());
        let (mut found, mut faults) = (Vec::new(), 0);
        let mut at = start;
        let mut count = 0;
        let mut is_shared = false;
        if !self.volume.has(at) {
            return (found, 1);
        }
        loop {
            if count == need {
                // The rest is behind the size.
                faults += 1;
                break;
            }
            if !named.add(at) {
                faults += u64::from(!is_shared);
                is_shared = true;
                // Another file has this part, but maybe not the rest.
                if count > self.volume.count.into() {
                    break;
                }
            }
            let is_new = seen.add(at);
            if size.is_none() {
                if !is_new {
                    break;
                }
                found.push(at);
            }
            count += 1;
            match self.link_before_cut(at) {
                Link::Next(next) => at = next,
                Link::End => break,
                _ => {
                    faults += 1;
                    break;
                }
            }
        }
        if size.is_some() && count < need {
            faults += 1;
        }
        (found, faults)
    }

    /// The clusters that files name, for a repair that needs free ones.
    pub fn named(&mut self) -> Result<&Bits> {
        if self.named.is_none() {
            let mut named = self.survey().named;
            if self.volume.other.is_some() {
                // What a file has in the other table only may be its text too.
                self.volume.swap_tables();
                let other = self.survey().named;
                self.volume.swap_tables();
                for (a, b) in named.0.iter_mut().zip(other.0) {
                    *a |= b;
                }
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
    /// Whether a file named a cluster when the check began.
    pub fn is_text(&mut self, cluster: u32) -> bool {
        if self.text.is_none() {
            self.text = Some(self.survey().text);
        }
        self.text.as_ref().is_some_and(|text| text.has(cluster))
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
