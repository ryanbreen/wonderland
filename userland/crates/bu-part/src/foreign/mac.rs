//! The Apple partition map: a sector that names the size of the blocks, then a sector for each
//! partition, the map and the free space among them. Each entry has a field for their number, of
//! which that of the first one counts.
use super::*;

/// The type of the partition that the map is in, and that of free space.
pub const MAP: &str = "Apple_partition_map";
pub const FREE: &str = "Apple_Free";
/// The type of the partition that a machine starts from.
pub const BOOTSTRAP: &str = "Apple_Bootstrap";

/// The sectors of a new map, and so the most entries that it can have.
pub(super) const ENTRIES: usize = 63;
/// A map with more entries than this one is none.
const MOST: usize = 4096;

/// The first sector of a disk, and an entry.
const DISK: &[u8] = b"ER";
const ENTRY: &[u8] = b"PM";

pub(super) fn is_there(f: &mut File, sector: usize) -> Result<bool> {
    Ok(read(f, 0, 2)? == DISK && read(f, sector, 2)? == ENTRY)
}

/// What the state of an entry says: valid, allocated, readable, and writable, and for one that a
/// Mac mounts also in use, and free of code that depends on its place.
fn state(kind: &str) -> usize {
    match kind {
        MAP | FREE => 0,
        "Apple_HFS" | "Apple_HFSX" => 0x7f,
        _ => 0x33,
    }
}

fn new_entry(e: &mut [u8], count: usize, p: &Partition) {
    e.fill(0);
    e[..2].copy_from_slice(ENTRY);
    for (at, n) in [(4, count), (8, p.start), (12, p.size), (84, p.size), (88, state(&p.kind))] {
        set32(e, at, n);
    }
    set_text(&mut e[16..48], &p.name);
    set_text(&mut e[48..80], &p.kind);
}

pub(super) fn begin(t: &mut Table) -> Result<()> {
    if t.sectors < ENTRIES + 2 {
        return Err(invalid());
    }
    let mut m = vec![0; (ENTRIES + 1) * t.sector];
    m[..2].copy_from_slice(DISK);
    set16(&mut m, 2, t.sector);
    set32(&mut m, 4, t.sectors.min(u32::MAX as usize));
    t.own.body = m;
    let mut map = partition(1, ENTRIES, MAP.into());
    map.name = "Apple".into();
    t.slots[0] = Some(map);
    Ok(())
}

/// The entries that a map has by its own word.
pub(super) fn count(m: &[u8], sector: usize) -> usize {
    be32(m, sector + 4)
}

/// The partition of an entry, which free space is not.
fn decode(e: &[u8]) -> Option<Partition> {
    let kind = text(&e[48..80]);
    if &e[..2] != ENTRY || kind == FREE || be32(e, 12) == 0 {
        return None;
    }
    let mut p = partition(be32(e, 8), be32(e, 12), kind);
    p.name = text(&e[16..48]);
    Some(p)
}

pub(super) fn load(f: &mut File, t: &mut Table) -> Result<()> {
    let count = be32(&read(f, t.sector, 512)?, 4);
    if !(1..=MOST).contains(&count) || count >= t.sectors {
        t.hidden = Some("the Apple partition map has no sensible number of entries; it can only be replaced by a new table, not changed");
        return Ok(());
    }
    let mut m = read(f, 0, (count + 1) * t.sector)?;
    let mut good = be16(&m, 2) == t.sector;
    let mut maps = Vec::new();
    t.slots = vec![None; count];
    for (i, e) in m.chunks_exact(t.sector).skip(1).enumerate() {
        if &e[..2] != ENTRY {
            good = false;
            continue;
        }
        if text(&e[48..80]) == MAP {
            maps.push([be32(e, 8), be32(e, 12)]);
        }
        t.slots[i] = decode(e);
    }
    // The map says how many entries there is room for.
    match maps[..] {
        [[1, room]] if good && room >= count && room < t.sectors && room <= MOST => {
            t.slots.resize(room, None);
            m = read(f, 0, (room + 1) * t.sector)?;
        }
        _ => {
            t.hidden = Some("the Apple partition map does not hold together; it can only be replaced by a new table, not changed");
        }
    }
    t.own.body = m;
    Ok(())
}

/// The order in which these changed sectors go to the disk, on which a map has OLD entries.
///
/// Entries that no reader comes to go first. Then the first entry has the new number, and after
/// it come the others, and what is left behind the last one. A partition that is smaller or gone
/// goes before the first entry, and one that is larger or new after free space, so that nothing
/// that is free is ever in a partition. A new map first says that it has one entry, itself.
pub(super) fn order(f: &mut File, t: &Table, body: &[u8], old: usize, sectors: Step) -> Result<Vec<Step>> {
    let size = t.sector;
    let new = count(body, size);
    let mut steps = vec![Step::new(); 6];
    if !t.loaded {
        let first = &body[size..2 * size];
        let mut alone = first.to_vec();
        set32(&mut alone, 4, 1);
        steps[0].push((size, alone));
        steps[2].push((size, first.to_vec()));
        for piece in sectors.into_iter().filter(|piece| piece.0 != size) {
            steps[if piece.0 / size <= new { 1 } else { 3 }].push(piece);
        }
        return Ok(steps);
    }
    for (at, e) in sectors {
        let i = match at / size {
            1 => 2,
            i if i > new => 5,
            i if i > old => 0,
            _ => match (decode(&read(f, at, size)?), decode(&e)) {
                (Some(_), None) => 1,
                (Some(had), Some(p)) if p.start == had.start && p.size < had.size => 1,
                (None, None) => 3,
                _ => 4,
            },
        };
        steps[i].push((at, e));
    }
    Ok(steps)
}

/// The free areas, as entries.
fn free(t: &Table) -> Vec<Partition> {
    const MOST: usize = u32::MAX as usize;
    let areas = t.left(t.first, t.sectors).into_iter().filter(|area| area.0 <= MOST);
    areas
        .map(|(from, to)| Partition { name: "Extra".into(), ..partition(from, (to - from).min(MOST), FREE.into()) })
        .collect()
}

pub(super) fn write(t: &Table) -> Result<Vec<u8>> {
    let mut m = t.own.body.clone();
    let old = if t.loaded { count(&m, t.sector) } else { 0 };
    let is_same = |(slot, e): (&Option<Partition>, &[u8])| match (slot, decode(e)) {
        (Some(p), Some(had)) => p.is_same(&had),
        (slot, had) => slot.is_none() && had.is_none(),
    };
    let entries = || t.slots.iter().zip(t.own.body.chunks_exact(t.sector).skip(1));
    if t.loaded && entries().take(old).all(is_same) && t.slots[old..].iter().all(Option::is_none) {
        return Ok(m);
    }
    // Free space goes where an entry is gone, and then behind the last one.
    let mut free = free(t).into_iter();
    let used = t.parts().last().map_or(0, |(i, _)| i);
    let holes = t.slots[..used].iter().filter(|slot| slot.is_none()).count();
    let count = used + free.len().saturating_sub(holes);
    if count > t.slots.len() {
        return Err(Error::other("the Apple partition map has no room for another entry"));
    }
    for (i, e) in m.chunks_exact_mut(t.sector).skip(1).enumerate() {
        let slot = t.slots.get(i).and_then(Option::as_ref);
        // Behind the last entry there can be something else than what is left of a longer map.
        if (old..count).contains(&i) && &e[..2] != ENTRY && e.iter().any(|b| *b != 0) {
            return Err(Error::other(format!("entry {} of the Apple partition map would go over something else", i + 1)));
        }
        let Some(p) = slot else {
            match free.next() {
                Some(p) => new_entry(e, count, &p),
                None if i < count => new_entry(e, count, &partition(0, 0, FREE.into())),
                None if i < old => e.fill(0),
                None => {}
            }
            continue;
        };
        let was_free = text(&e[48..80]) == FREE;
        if &e[..2] != ENTRY || was_free || be32(e, 8) != p.start {
            new_entry(e, count, p);
            continue;
        }
        // One that was there keeps what is not known here, like the code to start from.
        set32(e, 4, count);
        if be32(e, 12) != p.size {
            set32(e, 12, p.size);
            set32(e, 84, p.size.saturating_sub(be32(e, 80)));
        }
        if text(&e[16..48]) != p.name {
            set_text(&mut e[16..48], &p.name);
        }
        if text(&e[48..80]) != p.kind {
            set_text(&mut e[48..80], &p.kind);
            set32(e, 88, state(&p.kind));
        }
    }
    Ok(m)
}

pub(super) fn validate(t: &Table) -> Result<()> {
    let maps: Vec<_> = t.parts().filter(|(_, p)| p.kind == MAP).map(|(_, p)| (p.start, p.size)).collect();
    if maps != [(1, t.slots.len())] {
        return Err(Error::other("the partition with the Apple partition map cannot be changed"));
    }
    for (i, p) in t.parts() {
        if p.name.len() > 32 || p.name.contains('\0') || !(1..=32).contains(&p.kind.len()) || p.kind.contains('\0') {
            return Err(Error::other(format!("partition {i} has a name or a type that is too long")));
        }
    }
    write(t).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::{image, put};

    /// A map that parted 3.6 made with one partition from 20480 through 38911.
    #[test]
    fn a_map_is_the_one_that_parted_makes() {
        let mut f = image("mac", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Mac, 512).unwrap();
        let named = |name: &str, p| Partition { name: name.into(), ..p };
        t.slots[1] = Some(named("one", partition(20480, 18432, "Apple_HFS".into())));
        t.save(&mut f).unwrap();
        let m = read(&mut f, 0, 6 * 512).unwrap();
        assert_eq!(m[..8], [0x45, 0x52, 2, 0, 0, 6, 0x40, 0]);
        let entry = |i: usize| {
            let e = &m[512 * i..];
            (be32(e, 4), be32(e, 8), be32(e, 12), text(&e[16..48]), text(&e[48..80]), be32(e, 84), be32(e, 88))
        };
        assert_eq!(entry(1), (4, 1, 63, "Apple".into(), MAP.into(), 63, 0));
        assert_eq!(entry(2), (4, 20480, 18432, "one".into(), "Apple_HFS".into(), 18432, 0x7f));
        assert_eq!(entry(3), (4, 64, 20416, "Extra".into(), FREE.into(), 20416, 0));
        assert_eq!(entry(4), (4, 38912, 370688, "Extra".into(), FREE.into(), 370688, 0));
        assert_eq!(m[5 * 512..][..512], [0; 512]);
        // What an entry has besides stays, and a deleted one becomes free space.
        put(&mut f, 2, 120, b"68000");
        let mut t = Table::load_of(&mut f, 512, &[Scheme::Mac]).unwrap().unwrap();
        t.slots[4] = Some(named("two", partition(64, 100, "Apple_UNIX_SVR2".into())));
        t.slots[1].as_mut().unwrap().size = 100;
        t.save(&mut f).unwrap();
        assert_eq!(read(&mut f, 2 * 512 + 120, 5).unwrap(), b"68000");
        let mut t = Table::load_of(&mut f, 512, &[Scheme::Mac]).unwrap().unwrap();
        assert_eq!(t.parts().map(|(i, p)| (i, p.start, p.size)).collect::<Vec<_>>(), [(1, 1, 63), (2, 20480, 100), (5, 64, 100)]);
        t.slots[0] = None;
        assert!(t.validate().is_err());
        // The first entry has the number that counts. The next change puts another one right.
        put(&mut f, 3, 7, b"\x09");
        let mut t = Table::load_of(&mut f, 512, &[Scheme::Mac]).unwrap().unwrap();
        assert_eq!((t.changeable().is_ok(), t.parts().count()), (true, 3));
        assert_eq!(t.body().unwrap(), t.own.body);
        t.slots[4] = None;
        t.save(&mut f).unwrap();
        let m = read(&mut f, 0, 64 * 512).unwrap();
        assert!((1..=count(&m, 512)).all(|i| be32(&m, 512 * i + 4) == count(&m, 512)));
        // One without its mark is damage.
        put(&mut f, 3, 0, b"x");
        assert!(Table::load_of(&mut f, 512, &[Scheme::Mac]).unwrap().unwrap().changeable().is_err());
        // fdisk does not know the kind, and a new table of a PC leaves nothing of it.
        assert!(Table::load(&mut f).unwrap().is_none());
        Table::new(409600, Scheme::Dos, 512).unwrap().save(&mut f).unwrap();
        assert!(Table::load_of(&mut f, 512, &[Scheme::Mac]).unwrap().unwrap().is_dos());
    }

    #[test]
    fn damage_is_survived() {
        shake("mac-damage", Scheme::Mac, |t| {
            t.slots[1] = Some(partition(100, 16065, "Apple_HFS".into()));
            t.slots[2] = Some(partition(32130, 5000, "Linux_LVM".into()));
        });
    }
}
