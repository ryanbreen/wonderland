//! The classic MBR as fdisk and sfdisk show it. An extended partition starts
//! with the boot record of its first logical partition, and each record links
//! to the next. Nothing is refused for being odd, since a table that has to
//! be repaired has to be seen first; [`Table::validate`] judges what is saved.
use super::{long, read, Partition, Table};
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

/// The number of partitions past which nothing is read.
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
        } else {
            outer = Some((i, p.start));
        }
    }
    let Some((_, base)) = outer else {
        return Ok(());
    };
    let mut at = base;
    let mut seen = Vec::new();
    loop {
        // A chain that leaves the disk ends there.
        if at >= t.sectors {
            return Ok(());
        }
        let record = read(f, at * 512, 512)?;
        let number = t.slots.len() + 1;
        if record[510..] != [85, 170] {
            // The first record of an extended partition that nobody used.
            if at == base {
                return Ok(());
            }
            let note = format!("The boot record of partition {number} has no signature.");
            t.notes.push(note);
        }
        seen.push(at);
        // A record has one partition and one link, usually in this order.
        let (mut data, mut link) = (None, None);
        for e in record[446..510].chunks_exact(16) {
            if matches!(e[4], 5 | 15 | 0x85) {
                link = link.or(Some(base + long(e, 8)).filter(|_| long(e, 12) != 0));
            } else if let Some(p) = partition(e, at) {
                if data.is_none() {
                    data = Some(p);
                } else {
                    let note = format!("Ignoring extra data in partition table {number}.");
                    t.notes.push(note);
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
            return Ok(());
        };
        if seen.contains(&next) {
            let note = "The logical partitions are linked in a circle, and end here.";
            t.notes.push(note.into());
            return Ok(());
        }
        if t.slots.len() >= MOST || seen.len() >= 256 {
            t.notes.push(format!("Omitting partitions after #{MOST}."));
            return Ok(());
        }
        at = next;
    }
}

/// An extended partition starts with a boot record. Don't write one over the
/// first sector of what the disk still calls a partition with data.
pub(super) fn check(f: &mut File, t: &Table) -> Result<()> {
    for (i, p) in t.parts().filter(|(_, p)| !t.gpt && p.extended()) {
        let sector = read(f, p.start * 512, 512)?;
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

fn pack(sector: usize) -> [u8; 3] {
    let cylinder = sector / (255 * 63);
    if cylinder > 1023 {
        return [254, 255, 255];
    }
    [
        (sector / 63 % 255) as u8,
        ((sector % 63 + 1) | ((cylinder >> 2) & 192)) as u8,
        cylinder as u8,
    ]
}

/// The first and the last sector of P as its entry packs them: as the disk
/// has them while the partition stays where it was.
pub(super) fn positions(p: &Partition) -> Packed {
    match p.entry {
        Some(e) if (e.start, e.size) == (p.start, p.size) => e.packed,
        _ => [pack(p.start), pack(p.last())],
    }
}

impl Partition {
    /// The first and the last sector as cylinder, head, and sector.
    pub fn positions(&self) -> [String; 2] {
        positions(self).map(|[head, sector, cylinder]| {
            let cylinder = usize::from(cylinder) | usize::from(sector & 192) << 2;
            format!("{cylinder}/{head}/{}", sector & 63)
        })
    }
}

impl Table {
    /// What a check finds wrong with the partitions of a DOS table.
    pub fn problems(&self) -> Vec<String> {
        let mut found = Vec::new();
        let used = || self.parts().filter(|(_, p)| !p.extended() && p.size != 0);
        for (i, p) in used() {
            for (j, q) in used().filter(|&(j, _)| j > i) {
                if p.start <= q.last() && q.start <= p.last() {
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
    use crate::list::tests::{image, put, slot};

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
    fn logical_partitions_are_read_and_not_changed() {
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
        assert!(t.changeable().is_err() && t.save(&mut f).is_err());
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
        let part = |start, size, kind| partition(&slot(0, kind, start, size), 0);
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

    #[test]
    fn an_entry_keeps_its_cylinders_until_it_moves() {
        let mut e = slot(0, 0x83, 2048, 2048);
        e[1..4].copy_from_slice(&[1, 0x82, 3]);
        let mut p = partition(&e, 0).unwrap();
        assert_eq!(p.positions(), ["515/1/2", "0/0/0"]);
        p.size = 63 * 255 * 2000;
        assert_eq!(p.positions(), ["0/32/33", "1023/254/63"]);
    }
}
