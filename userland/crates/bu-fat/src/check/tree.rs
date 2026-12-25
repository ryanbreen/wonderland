//! The directories (FAT specification, section 6): their entries, the names,
//! and the entries that name a directory itself and the one that holds it.
use super::{
    chain::Next,
    lfn::{Pending, SUM},
    short::{self, Name, DOT, DOTS, END, FREE},
    Check,
};
use crate::{
    names::{from_entry, CodePage},
    volume::{fail, long, word, Link, Width},
};
use std::{
    collections::{HashMap, HashSet},
    io::{Error, Result},
    ops::Range,
};

pub const LABEL_BIT: u8 = 8;
pub const DIR_BIT: u8 = 0x10;
/// The most entries that a directory should have (FAT specification, section 6).
pub const DIR_SLOTS: usize = 1 << 16;
/// The place in the boot sector of the cluster where FAT32 has its root directory.
const ROOT: usize = 44;
/// How often the work starts again to write to a directory that shared a cluster.
const MOST_ROUNDS: u32 = 8;
/// The attributes of a part of a long name.
pub const LONG: u8 = 15;
/// Where an entry says that a part of its name is in lowercase.
const CASE: usize = 12;
/// The bit of that byte that a check does not let stand.
const RESERVED: u8 = 0x20;

/// 32 bytes of a directory, and their place on the disk.
#[derive(Clone, Copy)]
pub struct Slot {
    pub pos: u64,
    pub raw: [u8; 32],
}
impl Slot {
    pub fn is_free(&self) -> bool {
        matches!(self.raw[0], FREE | END)
    }
    pub fn is_long(&self) -> bool {
        !self.is_free() && self.raw[11] == LONG
    }
    pub fn name(&self) -> Name {
        std::array::from_fn(|i| self.raw[i])
    }
}

/// A file or a directory that an entry names. The first is the root directory.
pub struct Node {
    pub parent: u32,
    pub pos: u64,
    pub name: Name,
    pub attr: u8,
    pub start: u32,
    pub size: u32,
    /// The size before a repair made it smaller.
    pub old_size: u32,
    /// The time and the date of the last write.
    moment: (u16, u16),
    long: Option<Box<str>>,
    /// The parts of long names in front of the entry, also those that do not fit it.
    parts: Box<[u64]>,
    pub is_gone: bool,
}
impl Node {
    pub fn is_dir(&self) -> bool {
        self.attr & DIR_BIT != 0
    }
    pub fn is_label(&self) -> bool {
        self.attr & LABEL_BIT != 0
    }
    fn stamp(&self) -> String {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let (time, date) = self.moment;
        let month = usize::from(date >> 5 & 15).clamp(1, 12);
        format!(
            "Size {} bytes, date {:02}:{:02}:{:02} {} {:02} {:4}",
            self.size,
            time >> 11,
            time >> 5 & 63,
            (time & 31) * 2,
            MONTHS[month - 1],
            date & 31,
            1980 + (date >> 9)
        )
    }
}

/// Why the entries of a directory cannot be changed: this cluster of it is also one of
/// a file, or of another directory.
#[derive(Debug)]
struct Shared(u32);
impl std::fmt::Display for Shared {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}
impl std::error::Error for Shared {}
fn shared_in(e: &Error) -> Option<u32> {
    e.get_ref()?.downcast_ref().map(|&Shared(n)| n)
}

/// The first cluster that an entry names.
pub fn start_of(raw: &[u8], width: Width) -> u32 {
    let low = u32::from(word(raw, 26));
    match width {
        // The upper half is another field there: OS/2 keeps attributes in it.
        Width::ThirtyTwo => low | u32::from(word(raw, 20)) << 16,
        _ => low,
    }
}

impl Check<'_> {
    /// Check every directory from the root down. After some answers the work
    /// starts again, which the result says with `false`.
    pub fn tree(&mut self) -> Result<bool> {
        let root = self.volume.root_cluster();
        let last = self.volume.count + 1;
        self.owners = vec![0; last as usize + 1];
        self.files = 0;
        self.is_damage_left = false;
        (self.claims, self.text, self.named_here) = (None, None, None);
        self.refused.clear();
        if self.volume.other.is_some() {
            // A file may be cut before something else comes to what it had.
            self.named()?;
            self.is_text(2);
        }
        self.nodes = vec![Node {
            parent: 0,
            pos: 0,
            name: [b' '; 11],
            attr: DIR_BIT,
            start: root,
            size: 0,
            old_size: 0,
            moment: (0, 0),
            long: None,
            parts: Box::default(),
            is_gone: false,
        }];
        if self.volume.width == Width::ThirtyTwo {
            if root == 0 {
                return Err(fail(1, "No root directory!"));
            }
            if !self.volume.has(root) {
                return Err(fail(
                    1,
                    format!(
                        "Bad FAT32 root directory! (start cluster beyond limit: {root} > {last})"
                    ),
                ));
            }
            self.chain(0)?;
        }
        let mut dirs = vec![0];
        let mut read = HashSet::from([root]);
        while let Some(dir) = dirs.pop() {
            let files = self.directory(dir)?;
            self.step()?;
            for id in files.clone() {
                if self.nodes[id as usize].is_gone {
                    continue;
                }
                if self.chain(id)? == Next::Restart {
                    return Ok(false);
                }
                self.step()?;
            }
            let is_open = |&id: &u32| {
                let node = &self.nodes[id as usize];
                node.is_dir() && !node.is_gone && self.volume.has(node.start)
            };
            // One that still shares its clusters may hold itself.
            let mut open: Vec<u32> = files.filter(is_open).collect();
            open.retain(|&id| read.insert(self.nodes[id as usize].start));
            dirs.extend(open.into_iter().rev());
        }
        self.settle()
    }
    /// After all files. If an entry could not be written because its cluster was shared,
    /// but chains were cut since, the work starts again. The result says so with `false`.
    fn settle(&mut self) -> Result<bool> {
        // Every file that went this way has its own clusters by now.
        let is_cut = !std::mem::take(&mut self.cuts).is_empty();
        if self.refused.is_empty() && !self.is_damage_left {
            return Ok(true);
        }
        let found = self.survey();
        let mut is_better = is_cut || self.refused.iter().any(|&n| !found.is_shared(n));
        if !is_better && self.has_room()? {
            // Files whose entries are in the cluster that they share cannot leave it. So
            // the directory does.
            for &n in &self.refused {
                is_better |= self.to_move.insert(n);
            }
        }
        if !self.refused.is_empty() && is_better && self.rounds < MOST_ROUNDS {
            self.rounds += 1;
            return Ok(false);
        }
        self.is_damage_left |= !self.refused.is_empty();
        // What an entry still names is not lost.
        for n in 2..self.volume.count + 2 {
            if self.owners[n as usize] == 0 && found.named.has(n) {
                self.owners[n as usize] = u32::MAX;
            }
        }
        Ok(true)
    }

    /// Do some work on the entries of a directory. It stops before the first change if a
    /// cluster of the directory is not known to be its alone: that is said, and the
    /// result is `None`.
    pub fn within<T>(
        &mut self,
        dir: u32,
        work: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        (self.dir, self.is_alone) = (Some(dir), false);
        let done = work(self);
        self.dir = None;
        match done {
            Ok(done) => Ok(Some(done)),
            Err(e) => {
                let Some(n) = shared_in(&e) else {
                    return Err(e);
                };
                self.is_damage_left = true;
                self.refused.push(n);
                let text = "belongs to another file too. Writing nothing to this directory.";
                self.report(dir, &format!("  Cluster {n} {text}"))?;
                Ok(None)
            }
        }
    }
    /// Refuse to change a directory that shares a cluster.
    pub fn own(&mut self, dir: u32) -> Result<()> {
        if self.is_alone {
            return Ok(());
        }
        let start = self.nodes[dir as usize].start;
        if start != 0 {
            let clusters = self.clusters(start);
            if let Some(n) = self.first_shared(&clusters) {
                return Err(Error::other(Shared(n)));
            }
        }
        self.is_alone = true;
        Ok(())
    }
    /// Every change of an entry goes through here. It is made only if the cluster
    /// belongs to the directory alone, at least after the change.
    pub fn write_entry(&mut self, pos: u64, bytes: &[u8]) -> Result<bool> {
        if let Some(dir) = self.dir {
            self.own(dir)?;
        } else if let Some(cluster) = self.volume.cluster_at(pos) {
            if self.first_shared(&[cluster]).is_some() {
                let old = self.volume.read(pos, bytes.len())?;
                self.volume.write(pos, bytes)?;
                if self.first_shared(&[cluster]).is_some() {
                    self.volume.write(pos, &old)?;
                    self.is_damage_left = true;
                    self.refused.push(cluster);
                    return Ok(false);
                }
            }
        }
        self.repaired();
        self.volume.write(pos, bytes)?;
        Ok(true)
    }

    /// The path of a file, with the names that a person sees.
    pub fn path(&self, id: u32) -> String {
        let mut names = Vec::new();
        let mut id = id;
        while id != 0 {
            let node = &self.nodes[id as usize];
            names.push(match &node.long {
                Some(long) => long.to_string(),
                None => short::show(&node.name, &self.set.page),
            });
            id = node.parent;
        }
        names.reverse();
        format!("/{}", names.join("/"))
    }
    fn path_and_short(&self, id: u32) -> String {
        let node = &self.nodes[id as usize];
        let mut path = self.path(id);
        if node.long.is_some() {
            path += &format!(" ({})", short::show(&node.name, &self.set.page));
        }
        path
    }
    /// Say what is wrong with a file, below its path.
    pub fn report(&mut self, id: u32, text: &str) -> Result<()> {
        let path = self.path(id);
        self.ask.say(&format!("{path}\n{text}"))
    }

    /// Write a new name, start, size, or kind of a file to its entry. If that cannot be
    /// changed, the file is what it was, and the result is `false`.
    pub fn save(&mut self, id: u32) -> Result<bool> {
        if id == 0 {
            let start = self.nodes[0].start;
            self.set_boot(ROOT, &start.to_le_bytes())?;
            return Ok(true);
        }
        let node = &self.nodes[id as usize];
        let (pos, name, attr, start, size) =
            (node.pos, node.name, node.attr, node.start, node.size);
        let mut raw = self.volume.read(pos, 32)?;
        raw[..11].copy_from_slice(&name);
        raw[11] = attr;
        self.set_start(&mut raw, start);
        raw[28..].copy_from_slice(&size.to_le_bytes());
        if self.write_entry(pos, &raw)? {
            return Ok(true);
        }
        self.say_kept(id)?;
        let raw = self.volume.read(pos, 32)?;
        let there = (raw[11], start_of(&raw, self.volume.width));
        let node = &mut self.nodes[id as usize];
        // Its clusters are not those that a repair left it, so nobody goes there.
        node.is_gone = there.0 & DIR_BIT != 0 && there != (attr, start);
        (node.attr, node.start) = there;
        node.size = long(&raw, 28);
        Ok(false)
    }
    fn say_kept(&mut self, id: u32) -> Result<()> {
        let text = "  Its entry is in a cluster that belongs to another file too. Leaving it.";
        self.report(id, text)
    }
    pub fn set_start(&self, raw: &mut [u8], start: u32) {
        raw[26..28].copy_from_slice(&(start as u16).to_le_bytes());
        if self.volume.width == Width::ThirtyTwo {
            raw[20..22].copy_from_slice(&((start >> 16) as u16).to_le_bytes());
        }
    }
    /// Remove the entry of a file, and those of its long name. The result is `false` if
    /// they cannot be changed.
    pub fn delete(&mut self, id: u32) -> Result<bool> {
        let node = &mut self.nodes[id as usize];
        node.is_gone = true;
        let (pos, parts) = (node.pos, std::mem::take(&mut node.parts));
        let is_label = node.is_label();
        let mut raw = self.volume.read(pos, 32)?;
        raw[0] = FREE;
        if is_label {
            raw[11] = 0;
        }
        if !self.write_entry(pos, &raw)? {
            self.say_kept(id)?;
            return Ok(false);
        }
        for &at in &parts {
            self.write_entry(at, &[FREE])?;
        }
        Ok(true)
    }
    /// Remove a directory, or a file whose clusters it had already.
    fn drop_node(&mut self, id: u32) -> Result<()> {
        // Its own entry is in another directory.
        self.dir = None;
        let clusters = self.clusters(self.nodes[id as usize].start);
        if !self.delete(id)? {
            return Ok(());
        }
        for cluster in clusters {
            let owner = &mut self.owners[cluster as usize];
            if *owner == id + 1 {
                *owner = 0;
            }
        }
        Ok(())
    }
    /// The clusters of a chain that was checked.
    pub fn clusters(&self, start: u32) -> Vec<u32> {
        let mut found = Vec::new();
        let mut at = start;
        while self.volume.has(at) && found.len() <= self.volume.count as usize {
            found.push(at);
            match self.volume.link(at) {
                Link::Next(next) => at = next,
                _ => break,
            }
        }
        found
    }

    /// The slots of a directory, in order.
    pub fn slots(&self, id: u32) -> Result<Vec<Slot>> {
        let start = self.nodes[id as usize].start;
        if start == 0 {
            return self.slots_at(self.volume.root, self.volume.root_entries * 32);
        }
        let mut slots = Vec::new();
        for cluster in self.clusters(start) {
            slots.extend(self.slots_at(self.volume.place(cluster), self.volume.cluster)?);
        }
        Ok(slots)
    }
    pub fn slots_at(&self, pos: u64, len: u32) -> Result<Vec<Slot>> {
        self.reader().slots_at(pos, len)
    }
    pub fn put_slot(&mut self, slot: &mut Slot, raw: [u8; 32]) -> Result<()> {
        self.write_entry(slot.pos, &raw)?;
        slot.raw = raw;
        Ok(())
    }
    /// The first of so many free slots in a row. A directory that can grow
    /// does so when it has none. Those before `from` are not looked at.
    pub fn free_slots(
        &mut self,
        id: u32,
        slots: &mut Vec<Slot>,
        len: usize,
        from: usize,
    ) -> Result<Option<usize>> {
        loop {
            let mut run = 0;
            for (i, slot) in slots.iter().enumerate().skip(from) {
                run = if slot.is_free() { run + 1 } else { 0 };
                if run == len {
                    return Ok(Some(i + 1 - len));
                }
            }
            self.own(id)?;
            let last = self.clusters(self.nodes[id as usize].start).pop();
            // A chain that a file has too does not grow, and a full one cannot. One that ends
            // in a bad cluster would lose the mark.
            let can_grow = |&n: &u32| {
                self.owners[n as usize] == id + 1
                    && slots.len() < DIR_SLOTS
                    && self.volume.link(n) != Link::Bad
            };
            let last = last.filter(can_grow);
            let (Some(last), Some(new)) = (last, self.take_free(1)?) else {
                return Ok(None);
            };
            let new = new[0];
            let zeros = vec![0; self.volume.cluster as usize];
            self.volume.fill_now(&zeros, new)?;
            self.volume.set(new, Link::End);
            self.volume.set(last, Link::Next(new));
            self.owners[new as usize] = id + 1;
            slots.extend(self.slots_at(self.volume.place(new), self.volume.cluster)?);
        }
    }

    /// Check the entries of a directory, and give its files.
    fn directory(&mut self, id: u32) -> Result<Range<u32>> {
        let (first, files) = (self.nodes.len(), self.files);
        let done: Vec<bool> = self.set.wanted.iter().map(|w| w.done).collect();
        if let Some(found) = self.within(id, |check| check.checked(id))? {
            return Ok(found);
        }
        // Take the files as they are.
        self.nodes.truncate(first);
        self.files = files;
        for (want, done) in self.set.wanted.iter_mut().zip(done) {
            want.done = done;
        }
        for cluster in self.clusters(self.nodes[id as usize].start) {
            let slots = self.slots_at(self.volume.place(cluster), self.volume.cluster)?;
            let (slots, _) = self.reader().entries(slots);
            for slot in slots.iter().filter(|s| !s.is_free() && !s.is_long()) {
                if !matches!(slot.name(), DOT | DOTS) {
                    self.note(id, slot, None, Box::default());
                }
            }
        }
        Ok(first as u32..self.nodes.len() as u32)
    }
    /// Take a file from its entry.
    fn note(&mut self, dir: u32, slot: &Slot, long_name: Option<Box<str>>, parts: Box<[u64]>) {
        let raw = &slot.raw;
        self.files += 1;
        self.nodes.push(Node {
            parent: dir,
            pos: slot.pos,
            name: slot.name(),
            attr: raw[11],
            start: start_of(raw, self.volume.width),
            size: long(raw, 28),
            old_size: long(raw, 28),
            moment: (word(raw, 22), word(raw, 24)),
            long: long_name,
            parts,
            is_gone: false,
        });
    }
    fn checked(&mut self, id: u32) -> Result<Range<u32>> {
        let first = self.nodes.len() as u32;
        let mut slots = self.slots(id)?;
        if id != 0 && !self.dots(id, &mut slots)? {
            self.drop_node(id)?;
            return Ok(first..first);
        }
        self.entries(id, &mut slots)?;
        let files = first..self.nodes.len() as u32;
        if self.names(id, files.clone())? {
            self.twins(files.clone())?;
            Ok(files)
        } else {
            self.drop_node(id)?;
            self.nodes.truncate(first as usize);
            Ok(first..first)
        }
    }

    /// The first two entries: the directory itself, and the one that holds it.
    /// The answer may be to drop the directory, which the result says with `false`.
    fn dots(&mut self, id: u32, slots: &mut Vec<Slot>) -> Result<bool> {
        let node = &self.nodes[id as usize];
        let parent = match node.parent {
            0 => 0,
            parent => self.nodes[parent as usize].start,
        };
        let wanted = [
            (DOT, node.start, "'.'", "first"),
            (DOTS, parent, "'..'", "second"),
        ];
        for (i, (name, start, shown, place)) in wanted.into_iter().enumerate() {
            let slot = slots[i];
            let mut raw = [0; 32];
            if !slot.is_free() && matches!(slot.name(), DOT | DOTS) {
                raw = slot.raw;
                let is_right = slot.name() == name
                    && raw[11] & (DIR_BIT | LABEL_BIT) == DIR_BIT
                    && start_of(&raw, self.volume.width) == start;
                if is_right {
                    continue;
                }
                self.report(
                    id,
                    &format!("  Invalid {shown} entry in the {place} slot. Fixing."),
                )?;
            } else if slot.is_free() {
                self.report(
                    id,
                    &format!(
                        "  Expected a valid {shown} entry in the {place} slot, found free entry."
                    ),
                )?;
                let choices = ["Create entry", "Drop parent"];
                if self.ask.ask(("  Creating.", 1), &choices)? == 2 {
                    return Ok(false);
                }
            } else {
                match self.make_way(id, slots, i, shown)? {
                    None => return Ok(false),
                    Some(false) => continue,
                    Some(true) => {}
                }
            }
            raw[..11].copy_from_slice(&name);
            if raw[11] & DIR_BIT == 0 {
                raw[11] = DIR_BIT;
            }
            raw[11] &= !LABEL_BIT;
            self.set_start(&mut raw, start);
            self.put_slot(&mut slots[i], raw)?;
        }
        for (slot, name) in slots.iter_mut().zip([".", ".."]) {
            if matches!(slot.name(), DOT | DOTS) && slot.raw[CASE] & RESERVED != 0 {
                let dir = self.path(id);
                self.ask.say(&format!(
                    "{dir}/{name}\n  Is a dot with no 8.3 name flag set, clearing."
                ))?;
                let mut raw = slot.raw;
                raw[CASE] &= !RESERVED;
                self.put_slot(slot, raw)?;
            }
        }
        Ok(true)
    }
    /// Free one of the first two slots from the file that is in it. The result
    /// is `None` to drop the directory, and `false` if the file has no other place.
    fn make_way(
        &mut self,
        id: u32,
        slots: &mut Vec<Slot>,
        at: usize,
        shown: &str,
    ) -> Result<Option<bool>> {
        // A long name moves with its short one.
        let parts = slots[at..].iter().take_while(|s| s.is_long()).count();
        let end = at + parts;
        let Some(entry) = slots.get(end).copied().filter(|s| !s.is_free()) else {
            for slot in &mut slots[at..end] {
                self.put_slot(slot, [FREE; 32])?;
            }
            return Ok(Some(true));
        };
        let dir = self.path(id);
        let name = short::show(&entry.name(), &self.set.page);
        self.ask.say(&format!(
            "{dir}/{name}\n  Expected a valid {shown} entry in this slot."
        ))?;
        let choices = ["Drop entry", "Drop parent", "Move entry down"];
        match self.ask.ask(("  Moving entry down.", 3), &choices)? {
            1 => {}
            2 => return Ok(None),
            _ => {
                let Some(to) = self.free_slots(id, slots, parts + 1, 2)? else {
                    self.ask.say("No free entry found.")?;
                    self.is_damage_left = true;
                    return Ok(Some(false));
                };
                for i in 0..=parts {
                    let mut raw = slots[at + i].raw;
                    // No entry has the two bits above, so they mark text.
                    raw[11] &= 0x3f;
                    self.put_slot(&mut slots[to + i], raw)?;
                }
            }
        }
        for slot in &mut slots[at..=end] {
            let mut raw = slot.raw;
            raw[0] = FREE;
            self.put_slot(slot, raw)?;
        }
        Ok(Some(true))
    }

    /// Read the entries: join the parts of long names, and note the files.
    fn entries(&mut self, id: u32, slots: &mut [Slot]) -> Result<()> {
        let wanted = self.wanted_here(id);
        let mut pending = Pending::default();
        let mut parts = Vec::new();
        let own = if id == 0 { 0 } else { 2 };
        for i in 0..slots.len() {
            if i < own && matches!(slots[i].name(), DOT | DOTS) {
                continue;
            }
            let mut undeleted = false;
            if slots[i].raw[0] == FREE && slots[i].raw[11] != LONG {
                undeleted = self.undelete(&wanted, slots, i, &mut pending)?;
                parts.extend(pending.places());
            }
            let mut slot = slots[i];
            if slot.is_free() {
                self.orphan(&mut pending, &mut parts)?;
                parts.clear();
                continue;
            }
            if slot.is_long() {
                self.long_part(&mut pending, &mut parts, &mut slot)?;
                parts.push(slot.pos);
                continue;
            }
            let name = slot.name();
            let shown = short::show(&name, &self.set.page);
            let dropped = wanted.iter().copied().find(|&w| {
                let want = &self.set.wanted[w];
                let is_one = |n| is_same(&self.set.page, n, &name);
                !want.undelete && !want.done && want.path.last().is_some_and(is_one)
            });
            if let Some(w) = dropped.filter(|_| slot.raw[11] & LABEL_BIT == 0) {
                self.set.wanted[w].done = true;
                self.ask.say(&format!("Dropping {shown}"))?;
                pending = Pending::default();
                for pos in parts.drain(..) {
                    self.write_entry(pos, &[FREE])?;
                }
                let mut raw = slot.raw;
                raw[0] = FREE;
                self.put_slot(&mut slot, raw)?;
                continue;
            }
            let long_name = self.long_end(&mut pending, &name, &shown)?;
            if undeleted {
                self.relink(&mut slot)?;
            }
            self.note(id, &slot, long_name, std::mem::take(&mut parts).into());
            if self.set.list {
                let path = self.path_and_short(self.nodes.len() as u32 - 1);
                self.ask.say(&format!("Checking file {path}"))?;
            }
            self.odd_bits(&slot)?;
        }
        self.orphan(&mut pending, &mut parts)
    }

    /// Bits of the last entry that no file has.
    fn odd_bits(&mut self, slot: &Slot) -> Result<()> {
        let id = self.nodes.len() as u32 - 1;
        // The reference takes this one for a bad name, which a new name does not mend.
        if slot.raw[CASE] & RESERVED != 0 {
            self.report(id, "  Has a reserved bit set. Clearing it.")?;
            self.write_entry(slot.pos + CASE as u64, &[slot.raw[CASE] & !RESERVED])?;
        }
        let node = &self.nodes[id as usize];
        let has_text = node.is_dir() || node.size != 0;
        if node.is_label() && has_text && self.volume.has(node.start) {
            let kind = if node.is_dir() { "directory" } else { "file" };
            self.report(id, "  Is marked as a volume label, but has clusters.")?;
            let make = format!("Make it a {kind}");
            let auto = format!("  Making it a {kind}.");
            if self.ask.ask((&auto, 1), &[&make, "Keep it as a label"])? == 1 {
                self.nodes[id as usize].attr &= !LABEL_BIT;
                self.save(id)?;
            }
        }
        Ok(())
    }

    /// The options that name a file of this directory.
    fn wanted_here(&self, id: u32) -> Vec<usize> {
        if self.set.wanted.is_empty() {
            return Vec::new();
        }
        let mut path = Vec::new();
        let mut at = id;
        while at != 0 {
            path.push(self.nodes[at as usize].name);
            at = self.nodes[at as usize].parent;
        }
        path.reverse();
        let is_here = |want: &super::Wanted| {
            let dirs = &want.path[..want.path.len() - 1];
            !want.done
                && dirs.len() == path.len()
                && dirs
                    .iter()
                    .zip(&path)
                    .all(|(a, b)| is_same(&self.set.page, a, b))
        };
        (0..self.set.wanted.len())
            .filter(|&w| is_here(&self.set.wanted[w]))
            .collect()
    }
    pub fn report_wanted(&mut self) -> Result<()> {
        for want in std::mem::take(&mut self.set.wanted) {
            if !want.done {
                let what = if want.undelete { "undelete" } else { "drop" };
                let name = want.path.last().copied().unwrap_or_default();
                let name = short::show(&name, &self.set.page);
                self.ask
                    .say(&format!("Warning: did not {what} file {name}"))?;
            }
        }
        Ok(())
    }

    /// Give a deleted entry its first letter again if an option names it.
    fn undelete(
        &mut self,
        wanted: &[usize],
        slots: &mut [Slot],
        at: usize,
        pending: &mut Pending,
    ) -> Result<bool> {
        let name = slots[at].name();
        let fits = |&w: &usize| {
            let want = &self.set.wanted[w];
            let last = want.path.last();
            want.undelete
                && !want.done
                && last.is_some_and(|n| is_same_rest(&self.set.page, n, &name))
        };
        let mut found = wanted.iter().copied().filter(fits);
        let (Some(w), other) = (found.next(), found.next()) else {
            return Ok(false);
        };
        let new = *self.set.wanted[w].path.last().unwrap_or(&name);
        let shown = short::show(&new, &self.set.page);
        if other.is_some() {
            return Err(fail(1, format!("Ambiguous name: \"{shown}\"")));
        }
        if slots[at].raw[11] & DIR_BIT != 0 {
            return Err(fail(1, "Can't undelete directories."));
        }
        // Know what the other files have before this one is a file again.
        self.named()?;
        self.set.wanted[w].done = true;
        self.ask.say(&format!("Undeleting {shown}"))?;
        let mut raw = slots[at].raw;
        raw[0] = new[0];
        self.put_slot(&mut slots[at], raw)?;
        self.revive_long(pending, slots, at)?;
        Ok(true)
    }

    /// The names of a directory. The answer may be to drop the directory,
    /// which the result says with `false`.
    fn names(&mut self, dir: u32, files: Range<u32>) -> Result<bool> {
        let strict = self.set.strict_space;
        let is_broken =
            |check: &Self, id: u32| check.is_broken(&check.nodes[id as usize].name, strict);
        let broken = files.clone().filter(|&id| is_broken(self, id)).count();
        let total = files.len();
        if dir != 0 && total > 4 && broken * 3 > total {
            self.report(
                dir,
                &format!("  Has a large number of bad entries. ({broken}/{total})"),
            )?;
            let choices = ["Drop directory", "Keep directory"];
            if self
                .ask
                .ask(("  Not dropping it in auto-mode.", 2), &choices)?
                == 1
            {
                return Ok(false);
            }
        }
        if broken == 0 {
            return Ok(true);
        }
        let mut taken = self.taken(&files);
        for id in files {
            if self.nodes[id as usize].is_label() {
                continue;
            }
            while is_broken(self, id) {
                let shown = short::show(&self.nodes[id as usize].name, &self.set.page);
                self.report(id, &format!("  Bad short file name ({shown})."))?;
                let choices = ["Drop file", "Rename file", "Auto-rename", "Keep it"];
                match self.ask.ask(("  Auto-renaming it.", 3), &choices)? {
                    1 => {
                        self.files -= 1;
                        self.delete(id)?;
                        break;
                    }
                    2 => self.rename_as_asked(id, &mut taken)?,
                    3 => self.rename_alone(id, &mut taken)?,
                    _ => break,
                }
            }
        }
        Ok(true)
    }
    pub fn is_broken(&self, name: &Name, strict: bool) -> bool {
        self.reader().is_broken(name, strict)
    }
    fn taken(&self, files: &Range<u32>) -> Taken {
        let names = files.clone().map(|id| self.nodes[id as usize].name);
        Taken {
            names: names.collect(),
            next: 0,
        }
    }

    /// Two files with one name.
    fn twins(&mut self, files: Range<u32>) -> Result<()> {
        let mut same: HashMap<Name, Vec<u32>> = HashMap::new();
        let is_file = |check: &Self, id: u32| {
            !check.nodes[id as usize].is_gone && !check.nodes[id as usize].is_label()
        };
        for id in files.clone().filter(|&id| is_file(self, id)) {
            same.entry(self.nodes[id as usize].name)
                .or_default()
                .push(id);
        }
        if same.len() == files.len() {
            return Ok(());
        }
        let mut taken = self.taken(&files);
        for first in files {
            let name = self.nodes[first as usize].name;
            let Some(others) = same.get(&name).cloned() else {
                continue;
            };
            for second in others.into_iter().filter(|&id| id > first) {
                if !is_file(self, first) || self.nodes[first as usize].name != name {
                    break;
                }
                if !is_file(self, second) || self.nodes[second as usize].name != name {
                    continue;
                }
                let (a, b) = (
                    self.nodes[first as usize].stamp(),
                    self.nodes[second as usize].stamp(),
                );
                self.report(
                    first,
                    &format!("  Duplicate directory entry.\n  First    {a}\n  Second   {b}"),
                )?;
                let choices = [
                    "Drop first",
                    "Drop second",
                    "Rename first",
                    "Rename second",
                    "Auto-rename first",
                    "Auto-rename second",
                ];
                let answer = self.ask.ask(("  Auto-renaming second.", 6), &choices)?;
                let id = if answer % 2 == 1 { first } else { second };
                match answer {
                    1 | 2 => {
                        self.files -= 1;
                        self.delete(id)?;
                    }
                    3 | 4 => {
                        self.part_long(first, second, id)?;
                        self.rename_as_asked(id, &mut taken)?;
                    }
                    _ => {
                        self.part_long(first, second, id)?;
                        self.rename_alone(id, &mut taken)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Take the long name from one of two files if both have the same one.
    fn part_long(&mut self, first: u32, second: u32, id: u32) -> Result<()> {
        let long = |id: u32| self.nodes[id as usize].long.as_ref();
        if long(first).is_none() || long(first) != long(second) {
            return Ok(());
        }
        self.nodes[id as usize].long = None;
        for pos in std::mem::take(&mut self.nodes[id as usize].parts) {
            self.write_entry(pos, &[FREE])?;
        }
        Ok(())
    }
    fn rename(&mut self, id: u32, name: Name) -> Result<()> {
        let old = std::mem::replace(&mut self.nodes[id as usize].name, name);
        for pos in self.nodes[id as usize].parts.clone() {
            // The long name stays with the file if it was the file's.
            if self.volume.read(pos + SUM as u64, 1)? == [short::sum(&old)] {
                self.write_entry(pos + SUM as u64, &[short::sum(&name)])?;
            }
        }
        self.save(id)?;
        Ok(())
    }
    fn rename_as_asked(&mut self, id: u32, taken: &mut Taken) -> Result<()> {
        loop {
            let line = self.ask.line("New name: ")?;
            if line.iter().all(|&b| b == b' ') {
                continue;
            }
            match short::parse(&line) {
                Err(why) => self.ask.say(why)?,
                Ok(name) if name[0] == END => {
                    self.ask.say("A name cannot begin with this character.")?;
                }
                Ok(name) if taken.names.insert(name) => {
                    return self.rename(id, name);
                }
                Ok(_) => self.ask.say("Another file has this name.")?,
            }
        }
    }
    /// Give a file the first of the names FSCK0000.000 through FSCK9999.999
    /// that no other one has.
    fn rename_alone(&mut self, id: u32, taken: &mut Taken) -> Result<()> {
        for n in taken.next..10_000_000 {
            let text = format!("FSCK{n:07}");
            let mut name = [0; 11];
            name.copy_from_slice(text.as_bytes());
            if taken.names.insert(name) {
                taken.next = n + 1;
                self.rename(id, name)?;
                let shown = short::show(&name, &self.set.page);
                return self.ask.say(&format!("  Renamed to {shown}"));
            }
        }
        Err(fail(1, "There is no name left for a file."))
    }
}

/// The names of a directory, and the first number that a new one may have.
struct Taken {
    names: HashSet<Name>,
    next: u32,
}

/// Whether a name of an option is the one of an entry.
fn is_same(page: &CodePage, wanted: &Name, name: &Name) -> bool {
    page.raise(from_entry(*wanted)) == page.raise(from_entry(*name))
}
/// The same for a deleted one, whose first letter is lost.
fn is_same_rest(page: &CodePage, wanted: &Name, name: &Name) -> bool {
    let mut name = *name;
    name[0] = wanted[0];
    is_same(page, wanted, &name)
}
