//! The classic MBR as fdisk and sfdisk show it. An extended partition starts
//! with the boot record of its first logical partition, and each record links
//! to the next. Nothing is refused for being odd, since a table that has to
//! be repaired has to be seen first; [`Table::validate`] judges what is saved.
use super::{
    invalid, long, put32, read,
    save::{in_the_way, Old, Step},
    Partition, Scheme, Table,
};
use bu_uuid::Uuid;
use std::{
    fs::File,
    io::{Error, Result},
};

/// The first and the last sector of an entry, in cylinders, heads, and
/// sectors as the disk packs them.
type Packed = [[u8; 3]; 2];

/// What an entry on the disk says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    start: usize,
    size: usize,
    packed: Packed,
}

/// The number of partitions past which nothing is read or made.
const MOST: usize = 60;

fn partition(e: &[u8], base: usize) -> Option<Partition> {
    let (start, size) = (base + long(e, 8), long(e, 12));
    (e[4] != 0 || size != 0).then(|| Partition {
        start,
        size,
        kind: format!("{:x}", e[4]),
        boot: e[0] == 0x80,
        uuid: Uuid([0; 16]),
        name: String::new(),
        attributes: 0,
        entry: Some(Entry {
            start,
            size,
            packed: [[e[1], e[2], e[3]], [e[5], e[6], e[7]]],
        }),
    })
}

/// Fill T from the boot record M and from the records it leads to.
pub(super) fn load(f: &mut File, m: &[u8], t: &mut Table) -> Result<()> {
    t.id = format!("0x{:08x}", long(m, 440));
    let mut outer: Option<(usize, usize)> = None;
    for (i, e) in m[446..510].chunks_exact(16).enumerate() {
        t.slots[i] = partition(e, 0);
        let Some(p) = t.slots[i].as_ref().filter(|p| p.extended()) else {
            continue;
        };
        if outer.is_some() {
            let note = format!("Ignoring extra extended partition {}", i + 1);
            t.notes.push(note);
            let at = p.start;
            if at < t.sectors {
                t.odd |= read(f, at * t.sector + 446, 64)?.iter().any(|&b| b != 0);
            }
        } else {
            outer = Some((i, p.start));
        }
    }
    let Some((_, base)) = outer else {
        return Ok(());
    };
    t.chain = chain(f, base, t)?;
    // The record of a partition that is gone keeps the link to the next one
    // where the extended partition starts, until the table is written again.
    if let Some(first) = t.records.first_mut() {
        *first = base;
    }
    Ok(())
}

/// Read the boot records from the one in sector BASE on, and give their sectors.
/// What a new chain would not have makes the table an odd one.
fn chain(f: &mut File, base: usize, t: &mut Table) -> Result<Vec<usize>> {
    let mut at = base;
    let mut seen = Vec::new();
    loop {
        // A chain that leaves the disk ends there.
        if at >= t.sectors {
            (t.odd, t.torn) = (true, true);
            return Ok(seen);
        }
        let record = read(f, at * t.sector, 512)?;
        let number = t.slots.len() + 1;
        let used = record[446..510].iter().any(|&b| b != 0);
        if record[510..] != [85, 170] {
            // The first record of an extended partition that nobody used.
            if at == base && !used {
                return Ok(seen);
            }
            (t.odd, t.torn) = (true, true);
            let note = format!("The boot record of partition {number} has no signature.");
            t.notes.push(note);
        }
        seen.push(at);
        // A record has one partition and one link, usually in this order.
        let (mut data, mut link) = (None, None);
        for e in record[446..510].chunks_exact(16) {
            if matches!(e[4], 5 | 15 | 0x85) {
                let next = Some(base + long(e, 8)).filter(|_| long(e, 12) != 0);
                t.odd |= link.is_some() && next.is_some();
                link = link.or(next);
            } else if let Some(p) = partition(e, at) {
                if data.is_none() {
                    data = Some(p);
                } else {
                    let note = format!("Ignoring extra data in partition table {number}.");
                    t.notes.push(note);
                    t.odd = true;
                }
            }
        }
        match data.filter(|p| p.size != 0) {
            Some(p) => {
                t.slots.push(Some(p));
                t.records.push(at);
            }
            // The record of an extended partition without any.
            None if link.is_none() && t.records.is_empty() => {}
            None => t.notes.push(format!("omitting empty partition ({number})")),
        }
        let Some(next) = link else {
            return Ok(seen);
        };
        if seen.contains(&next) {
            let note = "The logical partitions are linked in a circle, and end here.";
            t.notes.push(note.into());
            (t.odd, t.torn) = (true, true);
            return Ok(seen);
        }
        if t.slots.len() >= MOST || seen.len() >= 256 {
            t.notes.push(format!("Omitting partitions after #{MOST}."));
            t.odd = true;
            return Ok(seen);
        }
        at = next;
    }
}

/// What a table with logical partitions needs beyond every other one: their
/// boot records in free sectors of the extended partition, each one before its
/// partition.
pub(super) fn validate(t: &Table) -> Result<()> {
    if t.is_gpt() || t.slots.len() == 4 {
        return Ok(());
    }
    let wrong = |i: usize, what: &str| Err(Error::other(format!("logical partition {i} {what}")));
    let Some((_, outer)) = t.extended() else {
        return wrong(5, "has no extended partition around it");
    };
    if t.records.len() != t.slots.len() - 4 || t.slots.len() > MOST {
        return Err(invalid());
    }
    for (k, &at) in t.records.iter().enumerate() {
        let Some(p) = &t.slots[4 + k] else {
            return Err(invalid());
        };
        if p.start < outer.start || p.last() > outer.last() {
            return wrong(5 + k, "is not entirely in the extended one");
        }
        let taken = |(_, q): (usize, &Partition)| (q.start..=q.last()).contains(&at);
        let elsewhere = match k {
            0 => at != outer.start,
            _ => at <= outer.start || t.records[..k].contains(&at),
        };
        if elsewhere || at >= p.start || t.parts().filter(|(i, _)| *i > 4).any(taken) {
            return wrong(5 + k, "has no room for its boot record");
        }
    }
    Ok(())
}

/// The 16 bytes that P has in the boot record in sector BASE.
pub(super) fn entry(p: &Partition, base: usize, geometry: [usize; 2]) -> Result<[u8; 16]> {
    let [first, last] = positions(p, geometry);
    let mut e = [0; 16];
    e[0] = if p.boot { 128 } else { 0 };
    e[1..4].copy_from_slice(&first);
    e[4] = u8::from_str_radix(&p.kind, 16).map_err(|_| invalid())?;
    e[5..8].copy_from_slice(&last);
    put32(&mut e, 8, p.start - base);
    put32(&mut e, 12, p.size);
    Ok(e)
}

/// Whether the entry E, which counts from sector BASE, says all that the table has of P.
fn says(e: &[u8], base: usize, p: &Partition, geometry: [usize; 2]) -> bool {
    partition(e, base).is_some_and(|had| {
        (had.start, had.size, &had.kind, had.boot) == (p.start, p.size, &p.kind, p.boot)
            && had.entry.map(|e| e.packed) == Some(positions(p, geometry))
    })
}

/// The end of the first sector, from the identifier on. An entry that says the same as before
/// keeps its bytes, and so does what is no part of the table.
pub(super) fn image(f: &mut File, t: &Table) -> Result<Vec<u8>> {
    let mut m = if t.loaded { read(f, 440, 72)? } else { vec![0; 72] };
    let id = u32::from_str_radix(t.id.trim_start_matches("0x"), 16).map_err(|_| invalid())?;
    put32(&mut m, 0, id as usize);
    m[70..].copy_from_slice(&[85, 170]);
    for (slot, e) in t.slots.iter().zip(m[6..70].chunks_exact_mut(16)) {
        match slot {
            None if partition(e, 0).is_some() => e.fill(0),
            None => {}
            Some(p) if says(e, 0, p, t.geometry) => {}
            Some(p) => e.copy_from_slice(&entry(p, 0, t.geometry)?),
        }
    }
    Ok(m)
}

/// The boot records of the extended partition: what is written before the table in the first
/// sector, and what after it.
pub(super) fn plan(f: &mut File, t: &Table, old: &Old) -> Result<[Vec<Step>; 2]> {
    let (mut early, mut late) = (Vec::new(), Vec::new());
    let Some((_, outer)) = t.extended() else {
        return Ok([early, late]);
    };
    let base = old.dos.as_ref().and_then(Table::extended).map(|(_, p)| p);
    let is_same = base.is_some_and(|p| p.start == outer.start);
    let mut chain = old.chain.clone();
    if is_same {
        chain.push(outer.start);
    } else if chain.contains(&outer.start) {
        // A record of the old table is where the new one has to start: it goes elsewhere first.
        let moved = old.dos.as_ref().map(|d| make_way(f, d, t, old)).transpose()?.flatten();
        let (steps, at) = moved.ok_or_else(|| in_the_way(outer.start))?;
        early.extend(steps);
        chain.retain(|sector| *sector != outer.start);
        chain.push(at);
    }
    if !is_same && old.has(outer.start) {
        return Err(in_the_way(outer.start));
    }
    if t.records.is_empty() {
        let mut record = vec![0; 72];
        record[70..].copy_from_slice(&[85, 170]);
        let place = outer.start * t.sector + 440;
        let had = read(f, place + 6, 64)?;
        // An unused record stays as it is, without a signature too.
        if !(is_same && t.loaded && had.iter().all(|b| *b == 0)) {
            let from = if is_same && t.loaded { 6 } else { 0 };
            early.push(vec![(place + from, record.split_off(from))]);
        }
        return Ok([early, late]);
    }
    // All of them are made before the first is written. Those that the disk does
    // not have yet come first, and the others from the last to the first, so that
    // no record leads to one that is not there, whatever ends this halfway.
    let [new, changed] = steps(f, t, outer, &chain, |at| !is_same && chain.contains(&at) || old.has(at))?;
    let piece = |(at, record): (usize, [u8; 512])| (at * t.sector, record.to_vec());
    early.push(new.into_iter().map(piece).collect());
    // An extended partition that grows does so before its records go beyond the old end.
    let grows = base.is_some_and(|p| p.size < outer.size);
    let side = if grows { &mut late } else { &mut early };
    side.extend(changed.into_iter().rev().map(|record| vec![piece(record)]));
    Ok([early, late])
}

/// Have the boot record of the old table D that is where the extended partition of T starts in
/// another sector, with the partition that it leads to in the same place as before.
fn make_way(f: &mut File, d: &Table, t: &Table, old: &Old) -> Result<Option<(Vec<Step>, usize)>> {
    let (Some((_, outer)), Some((_, new))) = (d.extended(), t.extended()) else {
        return Ok(None);
    };
    let Some(k) = d.records.iter().position(|at| *at == new.start).filter(|k| *k > 0 && !d.odd && d.records == d.chain) else {
        return Ok(None);
    };
    let taken = [&d.chain[..], &t.records].concat();
    let Some(at) = spare(d, &d.records, outer, &taken, k).filter(|at| !old.has(*at)) else {
        return Ok(None);
    };
    let mut places = d.records.clone();
    places[k] = at;
    let [mut copy, mut link] = records(f, d, &places, outer, &d.chain)?;
    copy.retain(|record| record.0 == at);
    link.retain(|record| record.0 == places[k - 1]);
    let steps = [copy, link].map(|step| step.into_iter().map(|(at, record)| (at * d.sector, record.to_vec())).collect());
    Ok(Some((steps.into(), at)))
}

/// Boot records, and the sectors that they go to.
type Records = Vec<(usize, [u8; 512])>;

/// What is to be written, as [`records`] gives it. Where two records would lead
/// elsewhere than before, a partition could be in neither chain between the two
/// writes. All but the first one then go to a sector that is not in use, so that a
/// single write to that one leads from the old chain to the new. So does one in a sector
/// that IS_NEEDED for the old table.
fn steps(f: &mut File, t: &Table, outer: &Partition, old: &[usize], is_needed: impl Fn(usize) -> bool) -> Result<[Records; 2]> {
    let mut places = t.records.clone();
    loop {
        let steps = records(f, t, &places, outer, old)?;
        let mut turned = Vec::new();
        for (at, record) in &steps[1] {
            if leads(&read(f, at * t.sector, 512)?) != leads(record) {
                turned.push(*at);
            }
        }
        let mut moved = false;
        for k in 1..places.len() {
            let must = is_needed(places[k]);
            if must || turned.len() > 1 && turned.contains(&places[k]) {
                match spare(t, &places, outer, old, k).filter(|at| !is_needed(*at)) {
                    Some(at) => places[k] = at,
                    None if must => return Err(in_the_way(places[k])),
                    // Without room for one, it is written where it is.
                    None => return Ok(steps),
                }
                moved = true;
            }
        }
        if !moved {
            return Ok(steps);
        }
    }
}

/// Where the partition and the next record of a boot record are.
fn leads(record: &[u8]) -> [Option<usize>; 2] {
    let find = |link: bool| {
        let mut entries = record[446..510].chunks_exact(16);
        let e = entries.find(|e| long(e, 12) != 0 && matches!(e[4], 5 | 15 | 0x85) == link);
        e.map(|e| long(e, 8))
    };
    [find(false), find(true)]
}

/// The last sector before logical partition K that is right behind what is there, and that
/// neither a partition nor a boot record has.
fn spare(t: &Table, places: &[usize], outer: &Partition, old: &[usize], k: usize) -> Option<usize> {
    let start = t.slots.get(4 + k)?.as_ref()?.start;
    let used = || t.parts().map(|(_, p)| p).filter(|p| !p.extended());
    let records = || places.iter().chain(old).copied();
    let behind = used()
        .map(Partition::last)
        .chain(records())
        .map(|at| at + 1);
    behind
        .filter(|at| {
            (outer.start + 1..start).contains(at)
                && !records().any(|other| other == *at)
                && !used().any(|p| (p.start..=p.last()).contains(at))
        })
        .max()
}

/// The boot records of T, at PLACES, that the disk does not have as they are: those
/// that are new to it, and those among the OLD ones, which keep what comes before
/// their entries in a table that was read.
fn records(
    f: &mut File,
    t: &Table,
    places: &[usize],
    outer: &Partition,
    old: &[usize],
) -> Result<[Records; 2]> {
    let (mut new, mut changed) = (Vec::new(), Vec::new());
    for (k, &at) in places.iter().enumerate() {
        let had = read(f, at * t.sector, 512)?;
        let is_old = old.contains(&at);
        let mut record = [0; 512];
        if is_old && t.loaded {
            record[..446].copy_from_slice(&had[..446]);
        }
        let part = |k: usize| t.slots.get(4 + k).and_then(Option::as_ref);
        let p = part(k).ok_or_else(invalid)?;
        record[446..462].copy_from_slice(&entry(p, at, t.geometry)?);
        let mut same = is_old && t.loaded && had[510..] == [85, 170];
        let (links, own): (Vec<_>, Vec<_>) = had[446..510]
            .chunks_exact(16)
            .filter(|e| e[4] != 0 || long(e, 12) != 0)
            .partition(|e| matches!(e[4], 5 | 15 | 0x85));
        same &= own.len() == 1 && says(own[0], at, p, t.geometry);
        if let (Some(&next), Some(q)) = (places.get(k + 1), part(k + 1)) {
            // The link has the next record and all that follows, up to the end
            // of the next partition, and counts from the extended partition.
            let link = Partition {
                start: next,
                size: q.start + q.size - next,
                kind: "5".into(),
                boot: false,
                entry: None,
                ..q.clone()
            };
            let link = entry(&link, outer.start, t.geometry)?;
            let kept = links.iter().find(|e| is_old && e[8..] == link[8..]);
            // Some links have another size. It has to change only with the partition.
            let stays = q.entry.is_some_and(|e| (e.start, e.size) == (q.start, q.size));
            same &= links.len() == 1 && links[0][8..12] == link[8..12] && (kept.is_some() || stays);
            record[462..478].copy_from_slice(kept.unwrap_or(&&link[..]));
        } else {
            same &= links.iter().all(|e| long(e, 12) == 0);
        }
        record[510..].copy_from_slice(&[85, 170]);
        if had != record && !same {
            let place = if is_old { &mut changed } else { &mut new };
            place.push((at, record));
        }
    }
    Ok([new, changed])
}

/// An extended partition starts with a boot record. Don't write one over the
/// first sector of what the disk still calls a partition with data, unless a
/// new table takes the place of all of them.
pub(super) fn check(f: &mut File, t: &Table) -> Result<()> {
    for (i, p) in t.parts().filter(|(i, p)| *i <= 4 && t.is_outer(p)) {
        let sector = read(f, p.start * t.sector, 512)?;
        if sector.iter().all(|&b| b == 0) {
            continue;
        }
        let mbr = read(f, 0, 512)?;
        let mut old = mbr[446..510].chunks_exact(16).map(|e| partition(e, 0));
        if mbr[510..] == [85, 170]
            && old.any(|q| q.is_some_and(|q| q.start == p.start && !q.extended()))
        {
            return Err(Error::other(format!(
                "partition {i} has data where an extended partition keeps its boot record: delete it, write the table, and add it again"
            )));
        }
    }
    Ok(())
}

/// The heads and the sectors of a track that every disk is said to have today.
pub(super) const GEOMETRY: [usize; 2] = [255, 63];

fn pack(sector: usize, [heads, track]: [usize; 2]) -> [u8; 3] {
    let cylinder = sector / (heads * track);
    if cylinder > 1023 {
        return [(heads - 1) as u8, (track | 192) as u8, 255];
    }
    [
        (sector / track % heads) as u8,
        ((sector % track + 1) | ((cylinder >> 2) & 192)) as u8,
        cylinder as u8,
    ]
}

/// A cylinder, a head, and a sector.
fn unpack([head, sector, cylinder]: [u8; 3]) -> [usize; 3] {
    let high = usize::from(sector & 192) << 2;
    [usize::from(cylinder) | high, usize::from(head), usize::from(sector & 63)]
}

/// The first and the last sector of P as its entry packs them: as the disk
/// has them while the partition stays where it was.
pub(super) fn positions(p: &Partition, geometry: [usize; 2]) -> Packed {
    match p.entry {
        Some(e) if (e.start, e.size) == (p.start, p.size) => e.packed,
        _ => [p.start, p.last()].map(|at| pack(at, geometry)),
    }
}

impl Partition {
    /// The first and the last sector as cylinder, head, and sector.
    pub fn positions(&self) -> [String; 2] {
        positions(self, GEOMETRY).map(|packed| {
            let [cylinder, head, sector] = unpack(packed);
            format!("{cylinder}/{head}/{sector}")
        })
    }
}

/// Why a partition cannot be made or changed as asked.
pub const ANOTHER: &str = "Extended partition already exists.";
const IN_USE: &str = "Cannot change type of the extended partition which is already used by logical partitions. Delete logical partitions first.";
const NO_MORE: &str = "The maximum number of partitions has been created.";

impl Table {
    /// The extended partition of a DOS table and its place among the slots. It
    /// is the first one of that type.
    pub fn extended(&self) -> Option<(usize, &Partition)> {
        let mut primary = self.parts().take_while(|(i, _)| self.is_dos() && *i <= 4);
        primary.find(|(_, p)| p.extended()).map(|(i, p)| (i - 1, p))
    }
    /// Whether slot I is for a logical partition.
    pub fn is_logical(&self, i: usize) -> bool {
        self.is_dos() && i >= 4
    }
    /// The sector after the last one that a partition from START on can have:
    /// that is where the next partition starts, or the next boot record.
    pub fn limit(&self, start: usize, logical: bool) -> usize {
        let used = self
            .parts()
            .filter(|(i, p)| !self.is_dos() && self.takes_room(i - 1, p) || self.is_dos() && (*i > 4) == logical);
        let mut stops: Vec<_> = used.map(|(_, p)| p.start).collect();
        if start > 0 {
            // The partition with the volume header holds the files of an SGI disk.
            stops.extend(self.files().into_iter().map(|file| file.0));
        }
        let mut end = match self.stop() {
            stop if stop > start => stop,
            _ => self.last + 1,
        };
        if logical {
            stops.extend(&self.records);
            end = self.extended().map_or(0, |(_, p)| p.last() + 1).min(end);
        }
        let next = stops.into_iter().filter(|&at| at > start).min();
        next.unwrap_or(end).min(end)
    }
    /// Where the boot record of a new logical partition at START goes: as far
    /// before it as partitions are aligned, or right behind what is there.
    /// `None` means that there is no room for both.
    pub fn record_for(&self, start: usize) -> Option<usize> {
        let (_, outer) = self.extended()?;
        if start <= outer.start || start > outer.last().min(self.last) {
            return None;
        }
        if self.records.is_empty() {
            return Some(outer.start);
        }
        let logical = self.parts().filter(|(i, _)| *i > 4);
        let ends = logical
            .filter(|(_, p)| p.start <= start)
            .map(|(_, p)| p.last() + 1);
        let records = self.records.iter().filter(|&&at| at <= start);
        let low = ends.chain(records.map(|at| at + 1)).max();
        let low = low.unwrap_or(outer.start + 1);
        (low < start).then(|| low.max(start.saturating_sub(self.grain())))
    }
    /// Add a logical partition behind the others, and give its place among the
    /// slots.
    pub fn add_logical(&mut self, p: Partition) -> Result<usize> {
        self.room_for_another()?;
        let start = p.start;
        let at = self.record_for(start);
        let at = at.ok_or_else(|| Error::other(format!("Start sector {start} out of range.")))?;
        self.records.push(at);
        self.slots.push(Some(p));
        Ok(self.slots.len() - 1)
    }
    /// Add a logical partition as `add_logical` does, also where the boot record of another
    /// one is, which moves then. A record goes to the last multiple of this many sectors
    /// before its partition, or right behind what is there.
    pub fn insert_logical(&mut self, p: Partition, cylinder: usize) -> Result<usize> {
        self.room_for_another()?;
        let (_, outer) = self.extended().ok_or_else(invalid)?;
        let base = outer.start;
        let start = p.start;
        let mut slots = self.slots.clone();
        slots.push(Some(p));
        let mut records = self.records.clone();
        records.push(base);
        let own = |slot: &Option<Partition>| slot.as_ref().map(|p| (p.start, p.last()));
        let mut parts: Vec<_> = slots[4..].iter().map(own).enumerate().collect();
        parts.sort_by_key(|(_, part)| *part);
        // The first sector behind what comes before a partition.
        let mut free = base + 1;
        for (k, part) in parts {
            let (first, last) = part.ok_or_else(invalid)?;
            if k > 0 && !(free..first).contains(&records[k]) {
                records[k] = free.max((first - 1) / cylinder * cylinder);
                if records[k] >= first {
                    return Err(Error::other(format!("Start sector {start} out of range.")));
                }
            }
            free = last + 1;
        }
        (self.slots, self.records) = (slots, records);
        Ok(self.slots.len() - 1)
    }
    /// The heads and the sectors of a track that whoever wrote a primary partition counted
    /// with. Two places in the first 1023 cylinders tell that, unless they are in one cylinder.
    pub fn told_geometry(&self) -> Option<[usize; 2]> {
        let told = |p: &Partition| {
            let entry = p.entry.filter(|e| e.size > 0)?;
            let places = [entry.start, entry.start + entry.size - 1];
            let [a, b] = entry.packed.map(|packed| unpack(packed).map(|n| n as i64));
            // Each says: cylinder * heads * track + head * track = place - sector + 1.
            let [x, y] = [places[0] as i64 - a[2] + 1, places[1] as i64 - b[2] + 1];
            let both = a[0] * b[1] - b[0] * a[1];
            if both == 0 || a[0].max(b[0]) >= 1023 || a[2].min(b[2]) == 0 {
                return None;
            }
            let [cylinder, track] = [x * b[1] - y * a[1], y * a[0] - x * b[0]].map(|n| (n % both == 0).then_some(n / both));
            let (cylinder, track) = (cylinder?, track?);
            let heads = (1..=63).contains(&track).then(|| cylinder / track)?;
            let fits = (1..=255).contains(&heads)
                && cylinder % track == 0
                && [a, b].iter().all(|at| at[1] < heads && at[2] <= track);
            fits.then_some([heads as usize, track as usize])
        };
        self.slots.iter().take(4).flatten().find_map(told)
    }
    /// Give each entry the cylinders, heads, and sectors that its first and its last sector
    /// have, and say whether one had others.
    pub fn correct_positions(&mut self) -> bool {
        let geometry = self.geometry;
        let mut any = false;
        for p in self.slots.iter_mut().flatten() {
            let had = positions(p, geometry);
            let entry = p.entry.take();
            if positions(p, geometry) == had {
                p.entry = entry;
            } else {
                any = true;
            }
        }
        any
    }
    /// Refuse one more logical partition than there can be.
    pub fn room_for_another(&self) -> Result<()> {
        if self.slots.len() < MOST {
            return Ok(());
        }
        Err(Error::other(NO_MORE))
    }
    /// Delete the partition in slot I, and tell whether there was one. The
    /// logical partitions after one of them move up, and they all go with the
    /// extended partition.
    pub fn remove(&mut self, i: usize) -> bool {
        let outer = self.extended().map(|(at, p)| (at, p.start));
        let Some(Some(_)) = self.slots.get(i) else {
            return false;
        };
        if self.is_logical(i) {
            self.slots.remove(i);
            self.records.remove(i - 4);
            if let (Some(first), Some((_, start))) = (self.records.first_mut(), outer) {
                *first = start;
            }
            return true;
        }
        self.slots[i] = None;
        if outer.is_some_and(|(at, _)| at == i) {
            self.slots.truncate(4);
            self.records.clear();
        }
        true
    }
    /// Whether the partition in slot I can get the type KIND: there is one
    /// extended partition at most, and it stays one while it is in use.
    pub fn retype(&self, i: usize, kind: &str) -> Result<()> {
        let extended = matches!(kind, "5" | "f" | "85");
        match self.extended() {
            Some((at, _)) if at == i && !extended && self.slots.len() > 4 => {
                Err(Error::other(IN_USE))
            }
            Some((at, _)) if at != i && extended => Err(Error::other(ANOTHER)),
            _ => Ok(()),
        }
    }
    /// Number the partitions in the order that they have on the disk, and tell
    /// whether that changed anything. Primary ones keep the numbers in use, and
    /// those of a GPT lose the gaps between them.
    pub fn reorder(&mut self) -> bool {
        let sort = |slots: &mut [Option<Partition>], close: bool| {
            let mut parts: Vec<_> = slots.iter().flatten().cloned().collect();
            let gap = close && slots[..parts.len()].iter().any(Option::is_none);
            if parts.is_sorted_by_key(|p| p.start) && !gap {
                return false;
            }
            parts.sort_by_key(|p| p.start);
            let mut parts = parts.into_iter();
            for slot in slots.iter_mut().filter(|slot| close || slot.is_some()) {
                *slot = parts.next();
            }
            true
        };
        match self.scheme {
            Scheme::Dos => {}
            Scheme::Gpt => return sort(&mut self.slots, true),
            // The number of a partition has a meaning there.
            _ => return false,
        }
        let (primary, logical) = self.slots.split_at_mut(4);
        let moved = sort(logical, false);
        if moved {
            self.records.sort_unstable();
        }
        sort(primary, false) || moved
    }
    /// What a check finds wrong with the partitions of a table that is no GPT.
    pub fn problems(&self) -> Vec<String> {
        if !self.is_dos() {
            return self.problems_of_foreign();
        }
        let mut found = Vec::new();
        let used = || self.parts().filter(|(_, p)| !p.extended() && p.size != 0);
        for (i, p) in used() {
            for (j, q) in used().filter(|&(j, _)| j > i) {
                if p.start <= q.last() && q.start <= p.last() {
                    found.push(format!("Partition {i}: overlaps partition {j}."));
                }
            }
        }
        // An overlap with an extended partition, unless one with a logical
        // partition in it tells the same.
        let overlap = |p: &Partition, q: &Partition| p.start <= q.last() && q.start <= p.last();
        let told = |p| {
            self.parts()
                .any(|(k, q)| k > 4 && q.size != 0 && overlap(p, q))
        };
        let primary = || self.parts().filter(|(i, p)| *i <= 4 && p.size != 0);
        for (i, p) in primary() {
            for (j, q) in primary().filter(|&(j, _)| j > i) {
                let other = match (p.extended(), q.extended()) {
                    (false, false) => continue,
                    (true, false) => Some(q),
                    (false, true) => Some(p),
                    (true, true) => None,
                };
                if overlap(p, q) && !other.is_some_and(told) {
                    found.push(format!("Partition {i}: overlaps partition {j}."));
                }
            }
        }
        let outer = self.parts().find(|(_, p)| p.extended());
        for (i, p) in self.parts().filter(|(i, _)| *i > 4) {
            let Some((j, q)) = outer else { break };
            if p.kind == "0" {
                found.push(format!("Partition {i}: empty."));
            } else if p.start < q.start || p.last() > q.last() {
                let text = format!("Logical partition {i}: not entirely in partition {j}.");
                found.push(text);
            }
        }
        found
    }
    /// The sectors that a DOS table takes, counted as sfdisk --verify does:
    /// up to the first partition, in each one, and the boot records.
    pub fn taken(&self) -> usize {
        let first = match &self.slots[0] {
            Some(p) if !p.extended() && p.size != 0 => p.start,
            _ => 1,
        };
        let used = self.parts().filter(|(_, p)| !p.extended());
        first + used.map(|(_, p)| p.size).sum::<usize>() + self.records.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{list::tests::{image, put, slot}, write};

    fn numbers(t: &Table) -> Vec<(usize, usize, usize)> {
        t.parts().map(|(i, p)| (i, p.start, p.size)).collect()
    }

    /// A disk of 64 MiB with an extended partition from sector 22528 on.
    fn disk(name: &str, records: &[(u64, &[Vec<u8>])]) -> File {
        image(name, 131072, |f| {
            put(f, 0, 446, &slot(0x80, 0x83, 2048, 20480));
            put(f, 0, 462, &slot(0, 5, 22528, 108544));
            put(f, 0, 510, &[0x55, 0xaa]);
            for &(at, entries) in records {
                put(f, at, 446, &entries.concat());
                put(f, at, 510, &[0x55, 0xaa]);
            }
        })
    }

    // The layouts and what sfdisk -d and -V of util-linux 2.41.5 say of them.
    #[test]
    fn logical_partitions_are_read() {
        let mut f = disk(
            "chain",
            &[
                (
                    22528,
                    &[slot(0, 0x83, 2048, 10240), slot(0, 5, 12288, 22528)],
                ),
                (
                    34816,
                    &[slot(0, 0x82, 2048, 20480), slot(0, 5, 34816, 6144)],
                ),
                (57344, &[slot(0x80, 0x8e, 2048, 4096)]),
            ],
        );
        let t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!(
            numbers(&t),
            [
                (1, 2048, 20480),
                (2, 22528, 108544),
                (5, 24576, 10240),
                (6, 36864, 20480),
                (7, 59392, 4096)
            ]
        );
        assert_eq!(t.records, [22528, 34816, 57344]);
        assert!(t.notes.is_empty() && t.problems().is_empty());
        assert_eq!(t.sectors - t.taken(), 73725);
    }

    #[test]
    fn odd_chains_are_read_as_far_as_they_go() {
        let first = || slot(0, 0x83, 2048, 10240);
        let next = || slot(0, 5, 12288, 22528);
        let second = || slot(0, 0x82, 2048, 20480);
        let read = |name: &str, records: &[(u64, &[Vec<u8>])]| {
            let t = Table::load(&mut disk(name, records)).unwrap().unwrap();
            (numbers(&t)[2..].to_vec(), t.notes)
        };
        let both = vec![(5, 24576, 10240), (6, 36864, 20480)];
        // An extended partition that nobody has used yet.
        assert_eq!(read("empty", &[]), (vec![], vec![]));
        // The link before the partition.
        let swapped = read(
            "swapped",
            &[(22528, &[next(), first()]), (34816, &[second()])],
        );
        assert_eq!(swapped, (both.clone(), vec![]));
        // A record with a link and no partition, which takes no number.
        let hole = read(
            "hole",
            &[(22528, &[slot(0, 0, 0, 0), next()]), (34816, &[second()])],
        );
        assert_eq!(hole.0, [(5, 36864, 20480)]);
        assert_eq!(hole.1, ["omitting empty partition (5)"]);
        let t = Table::load(&mut disk(
            "hole-chain",
            &[(22528, &[slot(0, 0, 0, 0), next()]), (34816, &[second()])],
        ));
        assert_eq!(t.unwrap().unwrap().chain, [22528, 34816]);
        // Links that lead back, off the disk, and to a record of zeros.
        let back = [second(), slot(0, 5, 0, 22528)];
        let circle = read("circle", &[(22528, &[first(), next()]), (34816, &back)]);
        assert_eq!(circle.0, both);
        assert_eq!(circle.1.len(), 1);
        let off = read("off", &[(22528, &[first(), slot(0, 5, 120000, 22528)])]);
        assert_eq!(off, (both[..1].to_vec(), vec![]));
        let zeros = read("zeros", &[(22528, &[first(), next()])]);
        assert_eq!((zeros.0, zeros.1.len()), (both[..1].to_vec(), 2));
    }

    #[test]
    fn overlaps_and_strays_are_told() {
        let mut f = image("strays", 131072, |f| {
            put(f, 0, 446, &slot(0, 5, 2048, 8192));
            put(f, 0, 462, &slot(0, 0x83, 6144, 200000));
            put(f, 0, 510, &[0x55, 0xaa]);
            put(f, 2048, 446, &slot(0, 0x83, 2048, 8192));
            put(f, 2048, 510, &[0x55, 0xaa]);
        });
        let t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!(
            t.problems(),
            [
                "Partition 2: overlaps partition 5.",
                "Logical partition 5: not entirely in partition 1."
            ]
        );
    }

    #[test]
    fn an_extended_partition_spares_data_but_not_an_old_record() {
        let mut f = disk("spare", &[(22528, &[slot(0, 0x83, 2048, 10240)])]);
        put(&mut f, 2048, 0, b"XFSB");
        let mut t = Table::load(&mut f).unwrap().unwrap();
        t.clear();
        let part = |start, size, kind| {
            let new = |p| Partition { entry: None, ..p };
            partition(&slot(0, kind, start, size), 0).map(new)
        };
        t.slots[0] = part(2048, 20480, 5);
        let refused = t.save(&mut f).unwrap_err().to_string();
        assert!(refused.starts_with("partition 1 has data"), "{refused}");
        // The new table takes the place of the old one with its record.
        t.slots[0] = part(2048, 20480, 0x83);
        t.slots[1] = part(22528, 1000, 5);
        t.save(&mut f).unwrap();
        let t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!(numbers(&t), [(1, 2048, 20480), (2, 22528, 1000)]);
    }

    /// Every byte of a disk image.
    fn bytes(f: &mut File) -> Vec<u8> {
        read(f, 0, 131072 * 512).unwrap()
    }

    #[test]
    fn a_damaged_record_is_not_an_unused_one() {
        let chain: &[(u64, &[Vec<u8>])] = &[
            (
                22528,
                &[slot(0, 0x83, 2048, 10240), slot(0, 5, 12288, 22528)],
            ),
            (34816, &[slot(0, 0x82, 2048, 20480)]),
        ];
        let mut f = disk("unsigned", chain);
        put(&mut f, 22528, 510, &[0x55, 0]);
        let before = bytes(&mut f);
        let mut t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!(numbers(&t)[2..], [(5, 24576, 10240), (6, 36864, 20480)]);
        assert_eq!(t.notes.len(), 1);
        t.slots[0].as_mut().unwrap().boot = false;
        assert!(t.changeable().is_err() && t.save(&mut f).is_err());
        assert!(bytes(&mut f) == before);
        // So is a link to a record that is none, and what a second extended
        // partition has.
        let only_link = [slot(0, 0, 0, 0), slot(0, 5, 12288, 22528)];
        let mut f = disk("link", &[(22528, &only_link)]);
        assert!(Table::load(&mut f).unwrap().unwrap().changeable().is_err());
        let mut f = disk("second", &[(22528, &[slot(0, 0x83, 8, 8)])]);
        assert!(Table::load(&mut f).unwrap().unwrap().changeable().is_ok());
        put(&mut f, 0, 450, &[5]);
        assert!(Table::load(&mut f).unwrap().unwrap().changeable().is_err());
    }

    /// The boot records of a disk from sector 22528 on, each one with its first
    /// byte and the types, starts, and sizes in it.
    type Record = (usize, u8, Vec<(u8, usize, usize)>);
    fn records(f: &mut File) -> Vec<Record> {
        let mut found = Vec::new();
        let mut at = 22528;
        loop {
            let b = read(f, at * 512, 512).unwrap();
            assert_eq!(b[510..], [85, 170]);
            let used = b[446..510].chunks_exact(16).filter(|e| e[4] != 0);
            let entries: Vec<_> = used.map(|e| (e[4], long(e, 8), long(e, 12))).collect();
            let next = entries.iter().find(|e| e.0 == 5).map(|e| 22528 + e.1);
            found.push((at, b[0], entries));
            match next {
                Some(next) => at = next,
                None => return found,
            }
        }
    }

    // The records are those of sfdisk 2.41.5 after the same changes.
    #[test]
    fn logical_partitions_are_deleted_added_and_sorted() {
        let chain: &[(u64, &[Vec<u8>])] = &[
            (
                22528,
                &[slot(0, 0x83, 2048, 16384), slot(0, 5, 18432, 12288)],
            ),
            (
                40960,
                &[slot(0, 0x82, 2048, 10240), slot(0, 5, 30720, 8192)],
            ),
            (53248, &[slot(0, 0x83, 2048, 6144)]),
        ];
        let mut f = disk("edit", chain);
        put(&mut f, 22528, 0, &[7]);
        put(&mut f, 40960, 0, &[8]);
        let mut t = Table::load(&mut f).unwrap().unwrap();
        assert!(t.remove(4) && !t.remove(6));
        t.save(&mut f).unwrap();
        // The next one takes the place of the first, with its record.
        let first = (22528, 7, vec![(0x82, 20480, 10240), (5, 30720, 8192)]);
        let last = (53248, 0, vec![(0x83, 2048, 6144)]);
        assert_eq!(records(&mut f), [first, last]);

        let mut t = Table::load(&mut f).unwrap().unwrap();
        let new = |start, size| Partition {
            entry: None,
            ..partition(&slot(0, 0x83, start, size), 0).unwrap()
        };
        assert!(t.add_logical(new(22528, 100)).is_err());
        assert!(t.add_logical(new(53248, 100)).is_err());
        assert_eq!(t.add_logical(new(24576, 16384)).unwrap(), 6);
        assert_eq!(t.records, [22528, 53248, 22529]);
        assert!(t.reorder() && !t.reorder());
        // The new record is written before the one that will lead to it.
        let outer = t.extended().unwrap().1;
        let parts = steps(&mut f, &t, outer, &t.chain, |_| false).unwrap();
        let sectors = parts.map(|part| part.iter().map(|r| r.0).collect::<Vec<_>>());
        assert_eq!(sectors, [vec![22529], vec![22528]]);
        t.save(&mut f).unwrap();
        assert_eq!(
            records(&mut f),
            [
                (22528, 7, vec![(0x83, 2048, 16384), (5, 1, 30719)]),
                (22529, 0, vec![(0x82, 20479, 10240), (5, 30720, 8192)]),
                (53248, 0, vec![(0x83, 2048, 6144)]),
            ]
        );
        let t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!(
            numbers(&t)[2..],
            [(5, 24576, 16384), (6, 43008, 10240), (7, 55296, 6144)]
        );

        // Nothing may cover a boot record or leave the extended partition,
        // which stays while it is in use.
        let refused = |change: fn(&mut Table)| {
            let mut t = Table::load(&mut disk("refused", chain)).unwrap().unwrap();
            change(&mut t);
            assert!(t.validate().is_err());
        };
        refused(|t| t.slots[5].as_mut().unwrap().size = 10241);
        refused(|t| t.slots[1].as_mut().unwrap().size = 38911);
        refused(|t| t.slots[1].as_mut().unwrap().start = 22527);
        refused(|t| t.slots[1].as_mut().unwrap().kind = "83".into());
        assert!(t.retype(1, "83").is_err() && t.retype(1, "f").is_ok());
        assert!(t.retype(4, "5").is_err());

        let mut t = Table::load(&mut f).unwrap().unwrap();
        (4..7).for_each(|_| assert!(t.remove(4)));
        t.save(&mut f).unwrap();
        assert_eq!(records(&mut f), [(22528, 7, vec![])]);
    }

    /// Any write can be the last, as when the power goes.
    #[test]
    fn every_partition_stays_in_the_chain_between_two_writes() {
        // Three partitions, which are linked in the order of the letters.
        let place = [
            (22528, 2048, 10240),
            (34816, 2048, 20480),
            (57344, 2048, 4096),
        ];
        let chain = |order: [usize; 3]| {
            let record = |k: usize| {
                let (at, start, size) = place[order[k]];
                let mut entries = vec![slot(0, 0x83, start, size)];
                if let Some(&next) = order.get(k + 1) {
                    let (next, start, size) = place[next];
                    entries.push(slot(0, 5, (next - 22528) as u32, start + size));
                }
                (at, entries)
            };
            [0, 1, 2].map(record)
        };
        let open = |name: &str, order| {
            let records = chain(order);
            let records: Vec<_> = records.iter().map(|(at, e)| (*at, &e[..])).collect();
            let mut f = disk(name, &records);
            let t = Table::load(&mut f).unwrap().unwrap();
            (f, t)
        };
        let (f, mut sorted) = open("sorted", [0, 2, 1]);
        assert!(sorted.reorder());
        let (g, mut again) = open("again", [0, 1, 2]);
        let second = again.slots[5].clone().unwrap();
        assert!(again.remove(5));
        again.add_logical(second).unwrap();
        for (mut f, t) in [(f, sorted), (g, again)] {
            let outer = t.extended().unwrap().1;
            let [new, changed] = steps(&mut f, &t, outer, &t.chain, |_| false).unwrap();
            assert_eq!((new.len(), changed.len()), (2, 1));
            for (at, record) in new.iter().rev().chain(changed.iter().rev()) {
                let now = Table::load(&mut f).unwrap().unwrap();
                let starts: Vec<_> = numbers(&now).iter().map(|p| p.1).collect();
                let there = [24576, 36864, 59392].iter().all(|s| starts.contains(s));
                assert!(there, "{starts:?}");
                write(&mut f, at * 512, record).unwrap();
            }
            let now = Table::load(&mut f).unwrap().unwrap();
            assert_eq!(numbers(&now), numbers(&t));
        }
    }

    #[test]
    fn a_kept_extended_partition_keeps_its_first_sector() {
        let mut f = disk("kept", &[]);
        put(&mut f, 22528, 0, &[7; 446]);
        let record = read(&mut f, 22528 * 512, 512).unwrap();
        let mut t = Table::load(&mut f).unwrap().unwrap();
        t.slots[0] = None;
        t.save(&mut f).unwrap();
        assert_eq!(read(&mut f, 22528 * 512, 512).unwrap(), record);
        t.slots[1].as_mut().unwrap().start += 2048;
        t.slots[1].as_mut().unwrap().size -= 2048;
        t.save(&mut f).unwrap();
        let moved = read(&mut f, 24576 * 512, 512).unwrap();
        assert_eq!(moved[446..], [&[0; 64][..], &[85, 170]].concat());
    }

    #[test]
    fn a_gpt_behind_a_damaged_mbr_is_not_a_dos_table() {
        let mut f = image("hidden", 131072, |_| ());
        let mut t = Table::new(131072, Scheme::Gpt, 512).unwrap();
        t.slots[0] = Some(Partition {
            start: 2048,
            size: 2048,
            kind: "0FC63DAF-8483-4772-8E79-3D69D8477DE4".into(),
            boot: false,
            uuid: crate::random().unwrap(),
            name: String::new(),
            attributes: 0,
            entry: None,
        });
        t.save(&mut f).unwrap();
        let (mbr, header) = (
            read(&mut f, 0, 512).unwrap(),
            read(&mut f, 512, 512).unwrap(),
        );
        for (kind, first) in [
            (Some(0xef), &header[..]),
            (None, &header),
            (Some(0xef), &[0; 512]),
        ] {
            put(&mut f, 0, 0, &mbr);
            put(&mut f, 1, 0, first);
            match kind {
                Some(kind) => put(&mut f, 0, 450, &[kind]),
                None => put(&mut f, 0, 446, &[0; 16]),
            }
            let before = bytes(&mut f);
            let mut t = Table::load(&mut f).unwrap().unwrap();
            assert!(!t.is_gpt() && t.notes.len() == 1);
            assert!(t.set_id("0x1").is_ok() && t.changeable().is_err());
            assert!(t.save(&mut f).is_err());
            t.clear();
            assert!(t.save(&mut f).is_err());
            assert!(bytes(&mut f) == before, "{kind:?}");
        }
        // Partitions of their own make a DOS table of it, which still leaves
        // the old GPT alone. A new table does not.
        put(&mut f, 1, 0, &header);
        put(&mut f, 0, 446, &slot(0, 0x83, 2048, 4096));
        let mut t = Table::load(&mut f).unwrap().unwrap();
        t.set_id("0x1").unwrap();
        t.save(&mut f).unwrap();
        assert_eq!(read(&mut f, 512, 512).unwrap(), header);
        Table::new(131072, Scheme::Dos, 512).unwrap().save(&mut f).unwrap();
        for at in [1, 131071] {
            assert_eq!(read(&mut f, at * 512, 8).unwrap(), [0; 8]);
        }
        assert!(Table::load(&mut f).unwrap().unwrap().changeable().is_ok());
    }

    #[test]
    fn a_disk_that_ends_before_its_gpt_cannot_be_changed() {
        let mut f = image("cut", 131072, |_| {});
        Table::new(131072, Scheme::Gpt, 512).unwrap().save(&mut f).unwrap();
        f.set_len(1000 * 512).unwrap();
        let t = Table::load(&mut f).unwrap().unwrap();
        assert!(!t.is_gpt() && t.readable().is_err() && t.changeable().is_err());
        assert!(crate::list::read(&mut f, 512, 1000, None).is_err());
        // Its protective entry alone stands for nothing.
        put(&mut f, 1, 0, &[0; 512]);
        assert!(Table::load(&mut f).unwrap().unwrap().readable().is_ok());
    }

    #[test]
    fn a_primary_partition_in_an_extended_one_is_told() {
        let mut f = disk("inside", &[]);
        put(&mut f, 0, 478, &slot(0, 0x83, 40960, 2048));
        let t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!(t.problems(), ["Partition 2: overlaps partition 3."]);
    }

    #[test]
    fn an_entry_keeps_its_cylinders_until_it_moves() {
        let mut e = slot(0, 0x83, 2048, 2048);
        e[1..4].copy_from_slice(&[1, 0x82, 3]);
        let mut p = partition(&e, 0).unwrap();
        assert_eq!(p.positions(), ["515/1/2", "0/0/0"]);
        p.size = 63 * 255 * 2000;
        assert_eq!(p.positions(), ["0/32/33", "1023/254/63"]);
    }

    /// A new partition can take the place of the boot record of the one behind it.
    #[test]
    fn a_covered_record_moves() {
        let chain: &[(u64, &[Vec<u8>])] = &[
            (22528, &[slot(0, 0x83, 2048, 2048), slot(0, 5, 18432, 12288)]),
            (40960, &[slot(0, 0x82, 2048, 10240)]),
        ];
        let read = || Table::load(&mut disk("cover", chain)).unwrap().unwrap();
        let new = |start, size| partition(&slot(0, 0x83, start, size), 0).unwrap();
        let mut t = read();
        t.add_logical(new(30000, 12000)).unwrap();
        assert!(t.validate().is_err());
        let mut t = read();
        assert_eq!(t.insert_logical(new(30000, 12000), 1000).unwrap(), 6);
        assert_eq!(t.records, [22528, 43000, 29000]);
        t.validate().unwrap();
        let mut t = read();
        t.insert_logical(new(26625, 16382), 1000).unwrap();
        assert_eq!(t.records, [22528, 43007, 26624]);
        // Without a sector for the record there is no room.
        let mut t = read();
        assert!(t.insert_logical(new(26625, 16383), 1000).is_err());
        assert_eq!((t.records.len(), t.slots.len()), (2, 6));
    }

    #[test]
    fn a_table_tells_the_geometry_that_it_was_made_with() {
        for geometry in [[255, 63], [4, 32], [16, 63]] {
            let told = |start, size| {
                let mut p = partition(&slot(0, 0x83, start, size), 0).unwrap();
                let packed = positions(&Partition { entry: None, ..p.clone() }, geometry);
                p.entry = p.entry.map(|e| Entry { packed, ..e });
                let mut t = Table::new(1 << 24, Scheme::Dos, 512).unwrap();
                t.slots[0] = Some(p);
                t.told_geometry()
            };
            assert_eq!(told(2048, 40000), Some(geometry));
            // Both ends are in one cylinder, or too far away to say.
            assert_eq!(told(0, 10), None);
            assert_eq!(told(2048, 1 << 24), None);
        }
    }
}
