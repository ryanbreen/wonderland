//! The disk label of the BSDs: little-endian numbers, a magic at both ends of its fixed part, up
//! to sixteen partitions, and a checksum that makes the XOR of all 16-bit words up to the last
//! partition zero. On a PC it is in the second sector of the disk, or of a partition of a DOS
//! table, and its partitions count from the start of the disk all the same. parted has it in
//! the first sector, 64 bytes from its start, as an Alpha wants it, with a sum of its own at the
//! end of the sector.
use super::*;
use crate::{long, put32};

pub(super) const MAGIC: [u8; 4] = [0x57, 0x45, 0x56, 0x82];
/// Where the label is in the first sector.
pub(super) const SPARE: usize = 64;
/// The bytes before the partitions, and of each.
const FIXED: usize = 148;
const ENTRY: usize = 16;

fn le16(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes([b[at], b[at + 1]]).into()
}
fn put16(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 2].copy_from_slice(&(n as u16).to_le_bytes())
}

/// The byte where a sector with a label starts, and the place of the label in it, on a disk
/// or in the partition that starts in sector FROM.
pub(super) fn place(f: &mut File, from: usize, sector: usize, end: usize) -> Result<Option<(usize, usize)>> {
    if from + 1 >= end {
        return Ok(None);
    }
    for (at, label) in [((from + 1) * sector, 0), (from * sector, SPARE)] {
        let m = read(f, at, 512)?;
        if m[label..label + 4] == MAGIC && m[label + 132..label + 136] == MAGIC {
            return Ok(Some((at, label)));
        }
    }
    Ok(None)
}

/// The most partitions that the label has room for.
fn most(label: usize) -> usize {
    match label {
        0 => 16,
        // The sum is behind them.
        _ => 8,
    }
}

fn sum(b: &[u8], count: usize) -> usize {
    b[..FIXED + count * ENTRY].chunks_exact(2).fold(0, |all, b| all ^ le16(b, 0))
}

/// The sum of the 64-bit words of an Alpha's first sector, which is its last one.
fn alpha(m: &[u8]) -> u64 {
    let words = m[..504].chunks_exact(8);
    words.fold(0, |all, b| all.wrapping_add(u64::from_le_bytes(b.try_into().unwrap())))
}

/// How many partitions the label says that it has.
pub(super) fn count(t: &Table) -> usize {
    le16(&t.own.body[t.own.label..], 138)
}

pub(super) fn begin(t: &mut Table) {
    t.first = 0;
    t.own.at = t.sector;
    t.own.label = 0;
    let [cylinders, heads, track] = t.own.shape;
    let mut m = vec![0; 512];
    fill(&mut m, t.sector, [cylinders, heads, track], cylinders * heads * track);
    // ST506, as fdisk has it.
    put16(&mut m, 4, 6);
    put16(&mut m, 72, 3600);
    t.own.body = m;
    let whole = t.own.slice.map_or([0, t.all()], |[first, last]| [first, last + 1 - first]);
    t.slots[2] = Some(partition(whole[0], whole[1], "0".into()));
    t.own.made = Some(2);
}

fn fill(b: &mut [u8], sector: usize, [cylinders, heads, track]: [usize; 3], all: usize) {
    b[..4].copy_from_slice(&MAGIC);
    for (at, n) in [(40, sector), (44, track), (48, heads), (52, cylinders), (56, heads * track), (60, all)] {
        put32(b, at, n);
    }
    put16(b, 74, 1);
    b[132..136].copy_from_slice(&MAGIC);
    put32(b, 140, 8192);
    put32(b, 144, 8192);
}

pub(super) fn load(f: &mut File, t: &mut Table, from: usize) -> Result<()> {
    let (at, label) = place(f, from, t.sector, t.sectors)?.ok_or_else(invalid)?;
    let m = read(f, at, 512)?;
    let b = &m[label..];
    (t.own.at, t.own.label) = (at, label);
    t.own.shape = [52, 48, 44].map(|at| long(b, at));
    let count = le16(b, 138);
    // The sum of parted's label is one of something else, and only that of the sector holds.
    let whole = label == SPARE && alpha(&m).to_le_bytes() == m[504..];
    let good = count <= most(label) && (whole || sum(b, count) == 0);
    if !good {
        t.hidden = Some("the checksum of the BSD disk label is wrong; it can only be replaced by a new table, not changed");
        t.notes.push("Detected a BSD disklabel with wrong checksum. It can only be replaced.".into());
    } else if long(b, 40) != t.sector {
        t.hidden = Some("the BSD disk label counts sectors of another size; it can only be replaced by a new table, not changed");
        t.notes.push("The BSD disklabel counts sectors of another size.".into());
    }
    t.slots = vec![None; most(label)];
    for i in 0..count.min(most(label)) {
        let e = &b[FIXED + ENTRY * i..][..ENTRY];
        if long(e, 0) > 0 {
            t.slots[i] = Some(partition(long(e, 4), long(e, 0), format!("{:x}", e[12])));
        }
    }
    t.own.body = m;
    Ok(())
}

pub(super) fn write(t: &Table) -> Vec<u8> {
    let mut m = t.own.body.clone();
    let b = &mut m[t.own.label..];
    let had = le16(b, 138);
    let used = t.parts().last().map_or(0, |(i, _)| i);
    let was = (0..had.min(t.slots.len())).rfind(|i| long(b, FIXED + ENTRY * i) > 0).map_or(0, |i| i + 1);
    // parted counts those that are there, and fdisk never fewer than there were.
    let count = if t.own.label == 0 || used == was || t.own.is_given { used.max(had) } else { used };
    for (i, slot) in t.slots.iter().enumerate() {
        let e = &mut b[FIXED + ENTRY * i..][..ENTRY];
        let is_there = i < had && long(e, 0) > 0;
        let Some(p) = slot else {
            if is_there {
                e.fill(0);
            }
            continue;
        };
        if !is_there && !t.own.is_given {
            e.fill(0);
        }
        put32(e, 0, p.size);
        put32(e, 4, p.start);
        e[12] = u8::from_str_radix(&p.kind, 16).unwrap_or(0);
    }
    put16(b, 138, count);
    put16(b, 136, 0);
    let check = sum(b, count);
    put16(b, 136, check);
    if t.own.label == SPARE {
        let check = alpha(&m);
        m[504..].copy_from_slice(&check.to_le_bytes());
    }
    m
}

/// Whether each partition is where the label has it.
fn is_unmoved(t: &Table) -> bool {
    let b = &t.own.body[t.own.label..];
    let count = le16(b, 138);
    t.slots.iter().enumerate().all(|(i, slot)| {
        let e = &b[FIXED + ENTRY * i..][..ENTRY];
        let had = (i < count && long(e, 0) > 0).then(|| (long(e, 4), long(e, 0)));
        slot.as_ref().map(|p| (p.start, p.size)) == had
    })
}

/// The entries that a label counts are its own. What lies behind them can be something else,
/// like code to start from, and then there is no room for another partition.
pub(super) fn validate(t: &Table) -> Result<()> {
    if let Some(why) = t.own.adrift.filter(|_| !is_unmoved(t)) {
        return Err(Error::other(why));
    }
    let b = &t.own.body[t.own.label..];
    let had = le16(b, 138);
    // A script gives all of a new label, which has nothing else.
    let used = if t.own.is_given { 0 } else { t.parts().last().map_or(0, |(i, _)| i) };
    for i in had..used {
        if b[FIXED + ENTRY * i..][..ENTRY].iter().any(|b| *b != 0) {
            let name = char::from(b'a' + i as u8);
            return Err(Error::other(format!("the label has no room for partition {name}: something else lies where its entry would go")));
        }
    }
    Ok(())
}

/// What a BSD label says of the drive.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub kind: usize,
    pub name: String,
    pub pack: String,
    pub flags: usize,
    /// The bytes of a sector, the sectors of a track, the tracks of a cylinder, the cylinders,
    /// and the sectors of a cylinder and of the disk.
    pub sizes: [usize; 6],
    /// The rotation speed, the interleave, and the skew of the tracks and of the cylinders.
    pub turns: [usize; 4],
    /// The times to switch heads, and to go to the next track.
    pub times: [usize; 2],
}

impl Table {
    pub fn drive(&self) -> Drive {
        let b = &self.own.body[self.own.label..];
        Drive {
            kind: le16(b, 4),
            name: text(&b[8..24]),
            pack: text(&b[24..40]),
            flags: long(b, 88),
            sizes: [40, 44, 48, 52, 56, 60].map(|at| long(b, at)),
            turns: [72, 74, 76, 78].map(|at| le16(b, at)),
            times: [80, 84].map(|at| long(b, at)),
        }
    }
    /// Change the numbers of the drive, but for the bytes of a sector.
    pub fn set_drive(&mut self, drive: &Drive) {
        let b = &mut self.own.body[self.own.label..];
        for (at, n) in [44, 48, 52, 56, 60].into_iter().zip(&drive.sizes[1..]) {
            put32(b, at, *n);
        }
        for (at, n) in [72, 74, 76, 78].into_iter().zip(drive.turns) {
            put16(b, at, n);
        }
        for (at, n) in [80, 84].into_iter().zip(drive.times) {
            put32(b, at, n);
        }
        self.own.shape = [drive.sizes[3], drive.sizes[2], drive.sizes[1]];
    }
    /// The bytes of a fragment and of a block of the file system in partition I, and the
    /// cylinders of a group.
    pub fn fragments(&self, i: usize) -> [usize; 3] {
        let e = &self.own.body[self.own.label + FIXED + ENTRY * i..][..ENTRY];
        let size = long(e, 8);
        [size, size.saturating_mul(e[13].into()), le16(e, 14)]
    }
    /// Give a new BSD label the place and the numbers that parted gives it.
    pub fn put_in_first_sector(&mut self) {
        let mut m = vec![0; 512];
        fill(&mut m[SPARE..], self.sector, self.own.shape, self.sectors);
        put16(&mut m, SPARE + 4, 4);
        put16(&mut m, SPARE + 72, 3600);
        self.own.body = m;
        (self.own.at, self.own.label) = (0, SPARE);
        self.slots = vec![None; 8];
        self.own.made = None;
    }

    /// The label in a partition of a DOS table, from sector FIRST through LAST. Its partitions
    /// count from the start of the disk or from that of the partition, and the third one says
    /// which: it stands for the disk, or for the partition, whose start is 0 in the second case,
    /// as FreeBSD's bsdlabel(8) shows it. The partition can have another place or size since, so
    /// only these count, with the ends as the disk counts:
    ///
    /// | c starts at          | c ends                                     | counts from   |
    /// |----------------------|--------------------------------------------|---------------|
    /// | FIRST, which isn't 0 | anywhere                                   | the disk      |
    /// | 0                    | behind all whole cylinders of the disk     | the disk      |
    /// | 0                    | before LAST                                | the partition |
    /// | 0                    | at LAST or later, and before the disk does | can't be told |
    /// | another sector       | anywhere                                   | can't be told |
    /// | there is no c        |                                            | can't be told |
    ///
    /// Where it can't be told, nothing may change that touches a start or a size.
    pub fn load_nested(f: &mut File, sector: usize, slice: [usize; 2]) -> Result<Option<Self>> {
        let sectors = bu_probe::size(f)? as usize / sector;
        if slice[1] >= sectors || place(f, slice[0], sector, slice[1] + 1)?.is_none() {
            return Ok(None);
        }
        let mut t = Self::empty(sectors, Scheme::Bsd, sector)?;
        t.loaded = true;
        load(f, &mut t, slice[0])?;
        let [first, last] = slice;
        let length = last + 1 - first;
        // All sectors of the disk, but for those behind its last cylinder.
        let cylinder = t.own.cylinder();
        let all = if cylinder < sectors { sectors / cylinder * cylinder } else { sectors };
        match t.slots[2].as_ref().map(|c| (c.start, c.size)) {
            _ if first == 0 => {}
            Some((start, _)) if start == first => {}
            Some((0, size)) if size >= all => {}
            Some((0, size)) if size <= last => {
                t.own.base = first;
                t.sectors -= first;
                t.own.slice = Some([0, length - 1]);
                [t.first, t.last] = [0, length - 1];
                t.notes.push("The partitions of this BSD disklabel count from the start of the partition that it is in, and are shown so.".into());
                return Ok(Some(t));
            }
            _ if t.hidden.is_none() => {
                t.own.adrift = Some("partition c of the BSD disk label is not clearly the partition that it is in, or the disk, so where the others start cannot be told; none can be made, moved, resized, or deleted");
                t.notes.push("Partition c of the BSD disklabel does not say where the others count from. Only types and the data of the drive can be changed.".into());
            }
            _ => {}
        }
        t.own.slice = Some(slice);
        [t.first, t.last] = slice;
        Ok(Some(t))
    }
    /// A new one there.
    pub fn new_nested(sectors: usize, sector: usize, slice: [usize; 2]) -> Result<Self> {
        let mut t = Self::empty(sectors, Scheme::Bsd, sector)?;
        t.own.shape = [sectors / (GEOMETRY[0] * GEOMETRY[1]), GEOMETRY[0], GEOMETRY[1]];
        t.own.slice = Some(slice);
        begin(&mut t);
        [t.first, t.last] = slice;
        t.own.at = (slice[0] + 1) * sector;
        t.slots[3] = Some(partition(0, t.all(), "0".into()));
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::{image, put};

    /// What parted 3.6 wrote for two partitions, on a disk of 4 heads and 32 sectors.
    #[test]
    fn a_label_in_the_first_sector_is_the_one_that_parted_makes() {
        let mut f = image("bsd-alpha", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Bsd, 512).unwrap();
        t.shape([4, 32]).unwrap();
        t.put_in_first_sector();
        t.slots[0] = Some(partition(98304, 77824, "8".into()));
        t.slots[1] = Some(partition(176128, 57344, "1".into()));
        t.save(&mut f).unwrap();
        let m = read(&mut f, 0, 512).unwrap();
        // parted's own has another sum, and one partition more than there are.
        let mut own = m.clone();
        own[200..204].copy_from_slice(&[0x36, 0x87, 3, 0]);
        own[504..].copy_from_slice(&[0x2a, 0x2d, 0x5f, 0x82, 0xfb, 0xc1, 0x5e, 0x82]);
        for bytes in [m, own] {
            put(&mut f, 0, 0, &bytes);
            let t = Table::load(&mut f).unwrap().unwrap();
            assert_eq!((t.scheme, t.parts().count(), t.changeable().is_ok()), (Scheme::Bsd, 2, true));
        }
    }

    #[test]
    fn a_label_in_a_partition_counts_from_the_start_of_the_disk() {
        let slice = [2048, 206847];
        let mut f = image("bsd-nested", 409600, |_| ());
        assert!(Table::load_nested(&mut f, 512, slice).unwrap().is_none());
        let mut t = Table::new_nested(409600, 512, slice).unwrap();
        t.slots[0] = Some(partition(2048, 20480, "7".into()));
        t.save(&mut f).unwrap();
        assert_eq!(read(&mut f, 2049 * 512, 4).unwrap(), MAGIC);
        let mut t = Table::load_nested(&mut f, 512, slice).unwrap().unwrap();
        assert_eq!(t.parts().map(|(i, p)| (i, p.start, p.size)).collect::<Vec<_>>(), [(1, 2048, 20480), (3, 2048, 204800), (4, 0, 401625)]);
        t.slots[1] = Some(partition(2000, 100, "1".into()));
        assert!(t.validate().is_err());
        put(&mut f, 2049, 140, b"x");
        let t = Table::load_nested(&mut f, 512, slice).unwrap().unwrap();
        assert!(t.changeable().is_err());
    }

    /// The third partition says where the others count from. The label itself is behind the first
    /// sector of the partition that it is in, whatever it says.
    #[test]
    fn the_third_partition_says_where_a_label_counts_from() {
        let slice = [100000, 299999];
        let label_on = |sectors: usize, slice: [usize; 2], a: usize, c: (usize, usize)| {
            let mut f = image("bsd-counts", sectors as u64, |_| ());
            Table::new_nested(sectors, 512, slice).unwrap().save(&mut f).unwrap();
            let mut m = read(&mut f, (slice[0] + 1) * 512, 512).unwrap();
            m[FIXED..].fill(0);
            for (i, (start, size, kind)) in [(a, 1000, 7), (0, 0, 0), (c.0, c.1, 0)].into_iter().enumerate() {
                put32(&mut m, FIXED + ENTRY * i, size);
                put32(&mut m, FIXED + ENTRY * i + 4, start);
                m[FIXED + ENTRY * i + 12] = kind;
            }
            put16(&mut m, 138, 8);
            put16(&mut m, 136, 0);
            let check = sum(&m, 8);
            put16(&mut m, 136, check);
            put(&mut f, slice[0] as u64 + 1, 0, &m);
            f
        };
        let label_in = |slice, c| label_on(409600, slice, 16, c);
        let label = |c| label_in(slice, c);
        let mut f = label((0, 200000));
        let mut t = Table::load_nested(&mut f, 512, slice).unwrap().unwrap();
        assert_eq!((t.own.base, t.first, t.last, t.notes.len()), (100000, 0, 199999, 1));
        assert_eq!(t.areas()[0], (1016, 198984));
        t.slots[1] = Some(partition(5000, 195000, "1".into()));
        t.save(&mut f).unwrap();
        let m = read(&mut f, 100001 * 512, 512).unwrap();
        assert_eq!([0, 4].map(|at| long(&m, FIXED + ENTRY + at)), [195000, 5000]);
        t.slots[1].as_mut().unwrap().size += 1;
        assert!(t.save(&mut f).is_err());
        assert!(read(&mut f, 512, 512).unwrap().iter().all(|b| *b == 0));
        // Each row of the table at load_nested, and both sides of each end in it. The disk has
        // 401625 sectors in whole cylinders. Where partition a starts says nothing.
        let (disk, partition_itself, unknown) = (Some(0), Some(100000), None);
        for (c, from) in [
            ((100000, 200000), disk),
            ((100000, 1000), disk),
            ((100000, 309600), disk),
            ((0, 409600), disk),
            ((0, 401625), disk),
            ((0, 401624), unknown),
            ((0, 300001), unknown),
            ((0, 300000), unknown),
            ((0, 299999), partition_itself),
            ((0, 200000), partition_itself),
            ((0, 1000), partition_itself),
            ((50000, 250000), unknown),
            ((99999, 200001), unknown),
            ((100001, 199999), unknown),
            ((0, 0), unknown),
        ] {
            for a in [16, 2048, 100000, 150000] {
                let t = Table::load_nested(&mut label_on(409600, slice, a, c), 512, slice).unwrap().unwrap();
                assert!(t.changeable().is_ok());
                assert_eq!(t.movable().is_ok().then_some(t.own.base), from, "{c:?}, a at {a}");
            }
        }
        // The partition had 60000 sectors, and was made smaller. Partition a counts from it, and
        // starts behind its first sector as the disk counts, too. A new one at 35000 would be at
        // 45000 of the disk, and go past the end of the partition.
        let small = [10000, 49999];
        let mut f = label_on(100000, small, 20000, (0, 60000));
        let had = read(&mut f, 10001 * 512, 512).unwrap();
        let mut t = Table::load_nested(&mut f, 512, small).unwrap().unwrap();
        t.slots[1] = Some(partition(35000, 10000, "7".into()));
        assert!(t.save(&mut f).unwrap_err().to_string().contains("cannot be told"));
        assert!(read(&mut f, 10001 * 512, 512).unwrap() == had);
        // Partitions that had 100000 sectors when the label was made, and became smaller, or
        // larger, or moved. Near the start of the disk, c covers a smaller one as the disk counts.
        for (slice, is_told) in [
            ([250000, 299999], true),
            ([250000, 399999], true),
            ([300000, 399999], true),
            ([2048, 202047], true),
            ([63, 100062], true),
            ([2048, 52047], false),
            ([60000, 79999], false),
        ] {
            let mut f = label_in(slice, (0, 100000));
            let mut t = Table::load_nested(&mut f, 512, slice).unwrap().unwrap();
            assert_eq!((t.movable().is_ok(), t.notes.len()), (is_told, 1), "{slice:?}");
            if is_told {
                let length = slice[1] + 1 - slice[0];
                assert_eq!((t.own.base, t.first, t.last), (slice[0], 0, length - 1), "{slice:?}");
                assert_eq!(t.areas()[0], (1016, length - 1016));
                t.slots[1] = Some(partition(1016, length - 1016, "7".into()));
                t.save(&mut f).unwrap();
            }
        }
        // Where it cannot be told, a partition gets another type, and stays where it is.
        for c in [(0, 0), (0, 300000), (16, 200000), (200000, 1000)] {
            let mut f = label(c);
            let mut t = Table::load_nested(&mut f, 512, slice).unwrap().unwrap();
            assert!(t.changeable().is_ok() && t.movable().is_err(), "{c:?}");
            t.slots[0].as_mut().unwrap().kind = "8".into();
            t.save(&mut f).unwrap();
            let had = read(&mut f, 100001 * 512, 512).unwrap();
            assert_eq!([0, 4].map(|at| long(&had, FIXED + at)), [1000, 16]);
            assert_eq!((had[FIXED + 12], sum(&had, 8)), (8, 0));
            let changes: [fn(&mut Table); 4] = [
                |t| t.slots[0] = None,
                |t| t.slots[0].as_mut().unwrap().size += 1,
                |t| t.slots[0].as_mut().unwrap().start += 1,
                |t| t.slots[5] = Some(partition(150000, 100, "7".into())),
            ];
            for change in changes {
                let mut t = Table::load_nested(&mut f, 512, slice).unwrap().unwrap();
                change(&mut t);
                assert!(t.save(&mut f).unwrap_err().to_string().contains("cannot be told"));
            }
            assert!(read(&mut f, 100001 * 512, 512).unwrap() == had);
        }
    }

    /// NetBSD's fourth partition has all sectors of the disk, also those behind its last cylinder.
    #[test]
    fn the_fourth_partition_can_stand_for_the_disk() {
        let mut f = image("bsd-fourth", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Bsd, 512).unwrap();
        t.shape([16, 63]).unwrap();
        assert_eq!(t.all(), 409248);
        t.slots[2] = Some(partition(2048, 407552, "0".into()));
        t.slots[0] = Some(partition(2048, 100000, "7".into()));
        for size in [409248, 409600] {
            t.slots[3] = Some(partition(0, size, "0".into()));
            t.save(&mut f).unwrap();
            let mut t = Table::load(&mut f).unwrap().unwrap();
            t.slots[1] = Some(partition(102048, 5000, "7".into()));
            assert!(t.validate().is_ok() && t.may_cover(3, &partition(0, size, "0".into())));
        }
        for (start, size, kind) in [(0, 409247, "0"), (0, 409600, "7"), (1, 409599, "0")] {
            t.slots[3] = Some(partition(start, size, kind.into()));
            assert!(t.validate().is_err(), "{start} {size} {kind}");
        }
    }

    #[test]
    fn damage_is_survived() {
        shake("bsd-damage", Scheme::Bsd, |t| {
            t.slots[0] = Some(partition(100, 16065, "7".into()));
            t.slots[7] = Some(partition(32130, 5000, "1".into()));
        });
    }
}
