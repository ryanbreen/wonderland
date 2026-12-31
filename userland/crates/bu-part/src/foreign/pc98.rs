//! The table of the PC-98: little-endian numbers, a first sector with the mark "IPL1", and
//! sixteen entries in the second one. They name places by cylinders, heads, and sectors, and
//! nothing on the disk says how many a cylinder has: whoever reads the table has to know that
//! of the drive.
use super::*;

const MARK: &[u8] = b"IPL1";
pub(super) const SLOTS: usize = 16;
const ENTRY: usize = 32;
const NAME: usize = 16;
/// The bits of the two bytes of a type that say that a machine starts from the partition, and
/// that it is not hidden.
const ACTIVE: u8 = 0x80;
/// The attribute of a hidden partition.
pub const HIDDEN: usize = 1;

pub(super) fn is_there(m: &[u8]) -> bool {
    &m[4..8] == MARK && m[510..512] == [85, 170]
}

pub(super) fn begin(t: &mut Table) -> Result<()> {
    if t.own.shape[0] < 2 {
        return Err(invalid());
    }
    let mut m = vec![0; 2 * t.sector];
    // Its first instruction returns to the machine, which then has nothing to start.
    m[0] = 0xcb;
    m[4..8].copy_from_slice(MARK);
    m[510..512].copy_from_slice(&[85, 170]);
    t.own.body = m;
    t.first = t.own.cylinder();
    Ok(())
}

pub(super) fn load(f: &mut File, t: &mut Table) -> Result<()> {
    t.own.body = read(f, 0, 2 * t.sector)?;
    decode_all(t);
    Ok(())
}

/// A place: the sector, the head, and the cylinder.
fn place(e: &[u8], [_, heads, track]: [usize; 3]) -> usize {
    (usize::from(u16::from_le_bytes([e[2], e[3]])) * heads + usize::from(e[1])) * track + usize::from(e[0])
}

fn decode(e: &[u8], shape: [usize; 3]) -> Option<[usize; 2]> {
    let start = place(&e[8..], shape);
    // An end without a head and a sector is that of the cylinder.
    let end = match e[12..14] {
        [0, 0] => place(&e[12..], shape) + shape[1] * shape[2],
        _ => place(&e[12..], shape) + 1,
    };
    Some([start, end.checked_sub(start).filter(|size| *size > 0)?])
}

fn decode_all(t: &mut Table) {
    let shape = t.own.shape;
    t.hidden = None;
    t.first = t.own.cylinder();
    for i in 0..SLOTS {
        let e = &t.own.body[t.sector + ENTRY * i..][..ENTRY];
        t.slots[i] = None;
        if e[..2] == [0, 0] {
            continue;
        }
        let Some([start, size]) = decode(e, shape) else {
            t.hidden = Some("a partition of the PC-98 table ends before it starts; the table can only be replaced by a new one, not changed");
            continue;
        };
        let mut p = partition(start, size, format!("{:02x}{:02x}", e[0] & !ACTIVE, e[1] & !ACTIVE));
        p.boot = e[0] & ACTIVE != 0;
        p.attributes = usize::from(e[1] & ACTIVE == 0) * HIDDEN;
        p.name = String::from_utf8_lossy(&e[16..]).trim_end_matches(['\0', ' ']).to_owned();
        t.slots[i] = Some(p);
    }
}

pub(super) fn write(t: &Table) -> Result<Vec<u8>> {
    let mut m = t.own.body.clone();
    let shape = t.own.shape;
    let cylinder = t.own.cylinder();
    for (i, slot) in t.slots.iter().enumerate() {
        let e = &mut m[t.sector + ENTRY * i..][..ENTRY];
        let Some(p) = slot else {
            if e[..2] != [0, 0] {
                e.fill(0);
            }
            continue;
        };
        if e[..2] == [0, 0] || decode(e, shape) != Some([p.start, p.size]) {
            let [first, last] = [p.start / cylinder, (p.start + p.size) / cylinder - 1];
            e[2..16].fill(0);
            for (at, n) in [(6, first), (10, first), (14, last)] {
                e[at..at + 2].copy_from_slice(&(n as u16).to_le_bytes());
            }
        }
        let kind = u16::from_str_radix(&p.kind, 16).map_err(|_| invalid())?.to_be_bytes();
        e[0] = kind[0] & !ACTIVE | if p.boot { ACTIVE } else { 0 };
        e[1] = kind[1] & !ACTIVE | if p.attributes & HIDDEN == 0 { ACTIVE } else { 0 };
        let name = p.name.as_bytes();
        if String::from_utf8_lossy(&e[16..]).trim_end_matches(['\0', ' ']) != p.name {
            e[16..].fill(b' ');
            e[16..][..name.len()].copy_from_slice(name);
        }
    }
    Ok(m)
}

pub(super) fn validate(t: &Table) -> Result<()> {
    let cylinder = t.own.cylinder();
    let wrong = |i: usize, what: &str| Err(Error::other(format!("partition {i} {what}")));
    for (i, p) in t.parts() {
        let old = &t.own.body[t.sector + ENTRY * (i - 1)..][..ENTRY];
        let is_old = old[..2] != [0, 0] && decode(old, t.own.shape) == Some([p.start, p.size]);
        if !is_old && (p.start % cylinder != 0 || p.size % cylinder != 0) {
            return wrong(i, "does not have whole cylinders");
        }
        if (p.start + p.size) / cylinder > 1 << 16 {
            return wrong(i, "ends after the last cylinder that the table can name");
        }
        if p.name.len() > NAME || p.name.contains('\0') {
            return wrong(i, "has a name that is too long");
        }
        if p.kind == "0000" && p.attributes & HIDDEN != 0 && !p.boot {
            return wrong(i, "has the type of an empty entry");
        }
    }
    write(t).map(|_| ())
}

impl Table {
    /// Have the table of a PC-98 count by the heads and the sectors of a track of this drive.
    pub fn count_by(&mut self, [heads, track]: [usize; 2]) {
        if self.scheme == Scheme::Pc98 && heads * track > 0 {
            self.own.shape = [self.sectors / (heads * track), heads, track];
            decode_all(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::{image, put};

    /// Entries that parted 3.6 made on a disk of 4 heads and 32 sectors.
    #[test]
    fn a_table_is_the_one_that_parted_makes() {
        let mut f = image("pc98", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Pc98, 512).unwrap();
        t.shape([4, 32]).unwrap();
        let mut p = partition(20480, 18432, "2062".into());
        (p.name, p.boot) = ("ext2".into(), true);
        t.slots[0] = Some(p);
        t.save(&mut f).unwrap();
        let own = [0xa0, 0xe2, 0, 0, 0, 0, 0xa0, 0, 0, 0, 0xa0, 0, 0, 0, 0x2f, 1];
        assert_eq!(read(&mut f, 512, 32).unwrap(), [&own[..], b"ext2            "].concat());
        assert_eq!(read(&mut f, 0, 8).unwrap(), [0xcb, 0, 0, 0, 0x49, 0x50, 0x4c, 0x31]);
        // Places inside cylinders stay when something else changes.
        put(&mut f, 1, 8, &[5, 2]);
        let mut t = Table::load_of(&mut f, 512, &[Scheme::Pc98]).unwrap().unwrap();
        t.count_by([4, 32]);
        let p = t.slots[0].as_mut().unwrap();
        assert_eq!((p.start, p.size), (20549, 18363));
        p.attributes = HIDDEN;
        t.save(&mut f).unwrap();
        assert_eq!(read(&mut f, 512, 16).unwrap(), [0xa0, 0x62, 0, 0, 0, 0, 0xa0, 0, 5, 2, 0xa0, 0, 0, 0, 0x2f, 1]);
        // It has the signature of a PC's table, and is none for those who do not know it.
        Table::new(409600, Scheme::Dos, 512).unwrap().save(&mut f).unwrap();
        assert!(Table::load_of(&mut f, 512, &[Scheme::Pc98]).unwrap().unwrap().is_dos());
    }

    #[test]
    fn damage_is_survived() {
        shake("pc98-damage", Scheme::Pc98, |t| {
            t.slots[0] = Some(partition(16065, 16065, "2062".into()));
            t.slots[5] = Some(partition(48195, 32130, "2011".into()));
        });
    }
}
