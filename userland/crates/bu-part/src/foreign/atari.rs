//! The root sector of the Atari: big-endian numbers, and four entries near the end of sector 0,
//! with a type of three letters each. One of them, XGM, holds logical partitions: a sector like
//! the first one leads to each, and to the next such sector. Without an XGM there can be eight
//! entries more. No number marks such a table, so its entries and its size have to make sense.
use super::*;

/// The size of the disk, the entries, those of a table without an XGM, and the list of bad
/// sectors.
const SIZE: usize = 450;
const MAIN: usize = 454;
const MORE: usize = 342;
const BAD: usize = 502;
const ENTRY: usize = 12;
/// What parted writes into an entry that is empty, by which it finds a table without partitions.
const EMPTY: [u8; ENTRY] = *b"\0PARTEDATARI";
const OUTER: &str = "XGM";
/// The attributes of a partition: the byte of its entry, in which other bits than the first say
/// that a machine starts from it, and whether it is a logical one.
pub const START: usize = 8;
pub const LOGICAL: usize = 1 << 8;
const IS_THERE: u8 = 1;
/// What the words of a root sector add up to, where a machine starts from it and where not.
const STARTS: usize = 0x1234;
const STAYS: usize = 0x4321;
/// The most logical partitions.
const MOST: usize = 128;

fn sum(m: &[u8]) -> usize {
    (0..256).fold(0, |all, i| (all + be16(m, 2 * i)) & 0xffff)
}

fn entry(m: &[u8], i: usize) -> &[u8] {
    let at = if i < 4 { MAIN + ENTRY * i } else { MORE + ENTRY * (i - 4) };
    &m[at..at + ENTRY]
}
fn entry_mut(m: &mut [u8], i: usize) -> &mut [u8] {
    let at = if i < 4 { MAIN + ENTRY * i } else { MORE + ENTRY * (i - 4) };
    &mut m[at..at + ENTRY]
}

/// The partition of an entry, if there is one that fits a disk of END sectors.
fn decode(e: &[u8], end: usize) -> Option<Partition> {
    let (start, size) = (be32(e, 4), be32(e, 8));
    let is_good = e[0] & IS_THERE != 0 && e[1..4].iter().all(u8::is_ascii_alphanumeric);
    if !is_good || start == 0 || size == 0 || start + size > end {
        return None;
    }
    let mut p = partition(start, size, text(&e[1..4]));
    p.attributes = (e[0] & !IS_THERE).into();
    Some(p)
}

pub(super) fn is_there(m: &[u8], sectors: usize) -> bool {
    let size = be32(m, SIZE);
    if size == 0 || size > sectors || m[510..512] == [85, 170] {
        return false;
    }
    let all: Vec<_> = (0..4).map(|i| entry(m, i)).collect();
    let is_marked = all.iter().any(|e| **e == EMPTY);
    let fits = |e: &&[u8]| e[0] & IS_THERE == 0 || decode(e, size).is_some();
    let known = is_marked || matches!(sum(m), STARTS | STAYS) && all.iter().any(|e| e[0] & IS_THERE != 0);
    known && all.iter().all(fits)
}

pub(super) fn begin(t: &mut Table) -> Result<()> {
    if t.sectors < 4 || t.sectors > i32::MAX as usize || t.sector != 512 {
        return Err(invalid());
    }
    let mut m = vec![0; 1024];
    set32(&mut m, SIZE, t.sectors);
    // The list of bad sectors is in the second one, and has none.
    set32(&mut m, BAD, 1);
    set32(&mut m, BAD + 4, 1);
    m[515] = 0xa5;
    for i in 0..4 {
        entry_mut(&mut m, i).copy_from_slice(&EMPTY);
    }
    t.own.body = m;
    t.first = 2;
    Ok(())
}

pub(super) fn load(f: &mut File, t: &mut Table) -> Result<()> {
    t.own.body = read(f, 0, 2 * t.sector)?;
    let m = t.own.body.clone();
    let end = be32(&m, SIZE);
    t.last = end - 1;
    t.first = 2;
    t.slots.clear();
    let mut found: Vec<_> = (0..4).filter_map(|i| decode(entry(&m, i), end)).collect();
    if found.iter().all(|p| p.kind != OUTER) {
        let more: Vec<_> = (4..12).map(|i| entry(&m, i)).collect();
        // Code to start from can be there instead.
        let fits = |e: &&[u8]| e[0] & IS_THERE == 0 && (e.iter().all(|b| *b == 0) || **e == EMPTY) || decode(e, end).is_some();
        if more.iter().all(fits) {
            found.extend(more.iter().filter_map(|e| decode(e, end)));
        } else {
            t.own.label = 4;
        }
    }
    let mut odd = t.sector != 512;
    for p in found {
        if p.kind != OUTER {
            t.slots.push(Some(p));
            continue;
        }
        odd |= t.own.outer.is_some() || !logical(f, t, &p)?;
        t.own.outer = Some(p);
    }
    if odd {
        t.hidden = Some("the logical partitions of the Atari table do not hold together; the table can only be replaced by a new one, not changed");
    }
    // There is always room for a new one.
    t.slots.resize(t.slots.len().max(4), None);
    Ok(())
}

/// Read the logical partitions, and tell whether they all make sense.
fn logical(f: &mut File, t: &mut Table, outer: &Partition) -> Result<bool> {
    let base = outer.start;
    let mut at = base;
    for _ in 0..MOST {
        t.chain.push(at);
        let m = read(f, at * t.sector, 512)?;
        let mut next = None;
        let mut own = None;
        for e in (0..4).map(|i| entry(&m, i)).filter(|e| e[0] & IS_THERE != 0) {
            // Both count from another sector.
            let Some(p) = decode(e, outer.last() + 1) else {
                return Ok(false);
            };
            let place = if p.kind == OUTER { &mut next } else { &mut own };
            if place.replace(p).is_some() {
                return Ok(false);
            }
        }
        match own {
            Some(mut p) if at + p.start + p.size <= outer.last() + 1 => {
                p.start += at;
                p.attributes |= LOGICAL;
                t.slots.push(Some(p));
            }
            None if next.is_none() && at == base => return Ok(true),
            _ => return Ok(false),
        }
        match next {
            None => return Ok(true),
            Some(p) if base + p.start > at && base + p.start < outer.last() => at = base + p.start,
            _ => return Ok(false),
        }
    }
    Ok(false)
}

/// What an entry says of this partition, which counts from sector FROM.
fn encode(p: &Partition, from: usize) -> [u8; ENTRY] {
    let mut e = [0; ENTRY];
    e[0] = p.attributes as u8 | IS_THERE;
    e[1..4].copy_from_slice(&p.kind.as_bytes()[..3]);
    set32(&mut e, 4, p.start - from);
    set32(&mut e, 8, p.size);
    e
}

fn seal(m: &mut [u8], whole: usize) {
    set16(m, 510, 0);
    let check = whole + 0x10000 - sum(m);
    set16(m, 510, check & 0xffff);
}

/// Seal a sector after a change. One without any stays as it is.
fn seal_again(m: &mut [u8], had: &[u8]) {
    if m != had {
        seal(m, if sum(had) == STARTS { STARTS } else { STAYS });
    }
}

pub(super) fn write(t: &Table) -> Result<Vec<u8>> {
    let mut m = t.own.body.clone();
    let outer = t.own.outer.iter();
    let mut all: Vec<_> = t.parts().map(|(_, p)| p).filter(|p| p.attributes & LOGICAL == 0).chain(outer).collect();
    let end = be32(&m, SIZE);
    // One that was there stays in its entry. With an XGM, and where code is, there are four.
    let count = if t.own.outer.is_some() || t.own.label > 0 { 4 } else { 12 };
    let mut free = Vec::new();
    for i in 0..count {
        let e = entry_mut(&mut m, i);
        let old = decode(e, end);
        let own = all.iter().position(|p| old.as_ref().is_some_and(|old| old.start == p.start));
        match own {
            Some(own) => e.copy_from_slice(&encode(all.remove(own), 0)),
            None => {
                if e[0] & IS_THERE != 0 {
                    e.copy_from_slice(if i < 4 { &EMPTY } else { &[0; ENTRY] });
                }
                free.push(i);
            }
        }
    }
    if all.len() > free.len() {
        return Err(Error::other("the Atari table has no room for another partition"));
    }
    for (p, i) in all.into_iter().zip(free) {
        entry_mut(&mut m, i).copy_from_slice(&encode(p, 0));
    }
    match t.loaded {
        true => seal_again(&mut m[..512], &t.own.body[..512]),
        false => seal(&mut m[..512], STAYS),
    }
    Ok(m)
}

/// A sector that leads to a logical partition: where it is, the partition, and the next such
/// sector with all that follows it, both as their entries say it.
type Record = (usize, Vec<[u8; ENTRY]>);

/// All of them.
fn records(t: &Table) -> Result<Vec<Record>> {
    let Some(outer) = &t.own.outer else {
        return Ok(Vec::new());
    };
    let mut parts: Vec<_> = t.parts().map(|(_, p)| p).filter(|p| p.attributes & LOGICAL != 0).collect();
    parts.sort_by_key(|p| p.start);
    let mut at = Vec::new();
    let mut low = outer.start;
    for p in &parts {
        // The first one is where the XGM starts, and the others right before their partitions
        // unless they are there already.
        let own = t.chain.iter().rfind(|at| (low..p.start).contains(at));
        let place = if low == outer.start { low } else { own.copied().unwrap_or(p.start - 1) };
        if place < low || p.start <= place {
            return Err(Error::other("a logical partition has no room for the sector that leads to it"));
        }
        at.push(place);
        low = p.start + p.size;
    }
    let mut found = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let mut entries = vec![encode(p, at[i])];
        if let Some(next) = parts.get(i + 1) {
            let link = partition(at[i + 1], next.start + next.size - at[i + 1], OUTER.into());
            entries.push(encode(&link, outer.start));
        }
        found.push((at[i], entries));
    }
    if found.is_empty() {
        found.push((outer.start, Vec::new()));
    }
    Ok(found)
}

/// The sectors that lead to the logical partitions, as far as they change: first those that
/// are new, and then the others, the last one first, so that each leads to one that is there.
pub(super) fn plan(f: &mut File, t: &Table, old: &Old) -> Result<Vec<Step>> {
    let mut steps = vec![Step::new()];
    // Those of a table that is gone are in the way.
    let is_same = t.loaded && t.own.outer.as_ref().map(|p| &p.start) == t.chain.first();
    for (at, entries) in records(t)?.into_iter().rev() {
        let had = read(f, at * t.sector, 512)?;
        if is_same && t.chain.contains(&at) {
            let mut own: Vec<_> = (0..4).map(|i| entry(&had, i)).filter(|e| e[0] & IS_THERE != 0).collect();
            own.sort_by_key(|e| &e[1..4] == OUTER.as_bytes());
            if own == entries {
                continue;
            }
            let mut m = had.clone();
            for i in 0..4 {
                entry_mut(&mut m, i).copy_from_slice(entries.get(i).unwrap_or(&[0; ENTRY]));
            }
            seal_again(&mut m, &had);
            steps.push(vec![(at * t.sector, m)]);
        } else if old.has(at) || old.chain.contains(&at) {
            return Err(in_the_way(at));
        } else {
            let mut m = vec![0; 512];
            for (i, e) in entries.iter().enumerate() {
                entry_mut(&mut m, i).copy_from_slice(e);
            }
            seal(&mut m, STAYS);
            steps[0].push((at * t.sector, m));
        }
    }
    Ok(steps)
}

pub(super) fn validate(t: &Table) -> Result<()> {
    let wrong = |i: usize, what: &str| Err(Error::other(format!("partition {i} {what}")));
    let outer = t.own.outer.as_ref().map(|p| [p.start, p.last()]);
    if outer.is_some_and(|[first, last]| first < t.first || last > t.last) {
        return Err(Error::other("the extended partition is not on the disk"));
    }
    for (i, p) in t.parts() {
        if p.kind.len() != 3 || p.kind == OUTER || !p.kind.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return wrong(i, "needs a type of three letters or digits");
        }
        let [inside, apart] = match outer {
            Some([first, last]) => [first < p.start && p.last() <= last, p.last() < first || p.start > last],
            None => [false, true],
        };
        if p.attributes & LOGICAL != 0 && !inside {
            return wrong(i, "is not in the extended partition");
        }
        if p.attributes & LOGICAL == 0 && !apart {
            return Err(Error::other("overlapping partitions"));
        }
    }
    records(t)?;
    write(t).map(|_| ())
}

impl Table {
    /// The partition of an Atari table that holds the logical ones. It has no number.
    pub fn xgm(&self) -> Option<&Partition> {
        self.own.outer.as_ref()
    }
    /// Make one, or change its size or its sectors, or take it away with all that is in it.
    pub fn set_xgm(&mut self, outer: Option<Partition>) {
        if outer.is_none() {
            self.slots.retain(|p| p.as_ref().is_none_or(|p| p.attributes & LOGICAL == 0));
        }
        self.own.outer = outer;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::{image, put};

    fn load(f: &mut File) -> Table {
        Table::load_of(f, 512, &[Scheme::Atari]).unwrap().unwrap()
    }
    fn parts(t: &Table) -> Vec<(usize, usize, usize, bool)> {
        t.parts().map(|(i, p)| (i, p.start, p.size, p.attributes & LOGICAL != 0)).collect()
    }

    /// The table that parted 3.6 made, with an extended partition and three in it.
    #[test]
    fn a_table_is_the_one_that_parted_makes() {
        let mut f = image("atari", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Atari, 512).unwrap();
        t.save(&mut f).unwrap();
        assert_eq!((load(&mut f).parts().count(), be16(&read(&mut f, 0, 512).unwrap(), 510)), (0, 0x51));
        t.set_xgm(Some(partition(77824, 116736, OUTER.into())));
        for (at, size, kind) in [(79872, 2048, "LNX"), (88064, 2048, "RAW"), (98304, 18432, "RAW")] {
            let mut p = partition(at, size, kind.into());
            p.attributes = LOGICAL;
            t.slots.push(Some(p));
        }
        t.save(&mut f).unwrap();
        let sums = [77824, 88063, 98303].map(|at| be16(&read(&mut f, at * 512, 512).unwrap(), 510));
        assert_eq!(sums, [0x6ad8, 0x17d2, 0xb877]);
        let mut t = load(&mut f);
        let mut all = vec![(1, 79872, 2048, true), (2, 88064, 2048, true), (3, 98304, 18432, true)];
        assert_eq!(parts(&t), all);
        // The second one is where the first was, and leads on. A new one in front has a number
        // before those in the extended partition only if its entry is.
        t.slots[0] = None;
        t.slots.push(Some(partition(2048, 2048, "GEM".into())));
        t.save(&mut f).unwrap();
        all = vec![(1, 88064, 2048, true), (2, 98304, 18432, true), (3, 2048, 2048, false)];
        assert_eq!(parts(&load(&mut f)), all);
        // A sector that leads back.
        put(&mut f, 77824, 454 + 16, &[0, 0, 0, 0]);
        assert!(load(&mut f).changeable().is_err());
    }

    #[test]
    fn a_table_without_an_xgm_has_twelve_entries() {
        let mut f = image("atari-more", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Atari, 512).unwrap();
        t.slots = (1..=12).map(|i| Some(partition(2048 * i, 2048, "RAW".into()))).collect();
        t.save(&mut f).unwrap();
        let mut t = load(&mut f);
        assert_eq!(t.parts().count(), 12);
        t.slots.push(Some(partition(2048 * 13, 2048, "RAW".into())));
        assert!(t.validate().is_err());
        t.slots.pop();
        t.set_xgm(Some(partition(2048 * 14, 2048, OUTER.into())));
        assert!(t.validate().is_err());
    }

    #[test]
    fn damage_is_survived() {
        shake("atari-damage", Scheme::Atari, |t| {
            t.slots[0] = Some(partition(100, 1000, "GEM".into()));
            t.slots[1] = Some(partition(30000, 5000, "LNX".into()));
            t.set_xgm(Some(partition(1100, 20000, OUTER.into())));
            let mut p = partition(1300, 700, "RAW".into());
            p.attributes = LOGICAL;
            t.slots.push(Some(p));
        });
    }
}
