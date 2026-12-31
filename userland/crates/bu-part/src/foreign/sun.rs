//! The disk label of SunOS, in sector 0: big-endian numbers, eight partitions that start on a
//! cylinder, and a checksum that makes the XOR of all 16-bit words zero.
use super::*;

/// The flags of a partition.
pub const UNMOUNTABLE: usize = 1;
pub const READ_ONLY: usize = 0x10;

/// Why a label that has no types cannot be changed.
pub const OLD: &str = "the Sun disk label is an old one without types; it can only be replaced by a new table, not changed";

const MAGIC: usize = 0xdabe;
const SANITY: usize = 0x600d_deee;

pub(super) fn is_there(m: &[u8]) -> bool {
    be16(m, 508) == MAGIC
}

fn sum(m: &[u8]) -> usize {
    (0..256).fold(0, |all, i| all ^ be16(m, 2 * i))
}

/// Whether the checksum is right.
pub(super) fn is_good(m: &[u8]) -> bool {
    sum(m) == 0
}

pub(super) fn begin(t: &mut Table) {
    let [cylinders, heads, track] = t.own.shape;
    // The numbers of cylinders have 16 bits.
    let cylinders = cylinders.min(65535);
    t.own.shape[0] = cylinders;
    let mut m = vec![0; 512];
    let name = format!("Linux cyl {cylinders} alt 0 hd {heads} sec {track}");
    m[..name.len()].copy_from_slice(name.as_bytes());
    set32(&mut m, 128, 1);
    set16(&mut m, 140, 8);
    set32(&mut m, 188, SANITY);
    set16(&mut m, 420, 5400);
    set16(&mut m, 422, cylinders);
    set16(&mut m, 430, 1);
    set16(&mut m, 432, cylinders);
    set16(&mut m, 436, heads);
    set16(&mut m, 438, track);
    set16(&mut m, 508, MAGIC);
    t.own.body = m;
}

pub(super) fn load(f: &mut File, t: &mut Table) -> Result<()> {
    let m = read(f, 0, 512)?;
    t.own.shape = [432, 436, 438].map(|at| be16(&m, at));
    if !is_good(&m) || t.own.shape[1..].contains(&0) {
        t.hidden = Some("the checksum of the Sun disk label is wrong; it can only be replaced by a new table, not changed");
        t.notes.push("Detected sun disklabel with wrong checksum. It shows no partitions, and can only be replaced.".into());
        t.own.shape = [t.sectors / (GEOMETRY[0] * GEOMETRY[1]), GEOMETRY[0], GEOMETRY[1]];
        t.own.body = m;
        return Ok(());
    }
    // Old labels end their text here, and have no types.
    let has_types = be32(&m, 128) == 1 && be32(&m, 188) == SANITY && be16(&m, 140) == 8;
    if !has_types && m[128..192].iter().any(|b| *b != 0) {
        t.hidden = Some("the Sun disk label has a version that is not known; it can only be replaced by a new table, not changed");
        t.notes.push("The Sun disk label has a version that is not known.".into());
    } else if !has_types {
        t.hidden = Some(OLD);
    }
    for i in 0..8 {
        let (start, size) = (be32(&m, 444 + 8 * i), be32(&m, 448 + 8 * i));
        if size == 0 {
            continue;
        }
        let [kind, flags] = match has_types {
            true => [142, 144].map(|at| be16(&m, at + 4 * i)),
            // The third one is the whole disk by custom.
            false => [if i == 2 { 5 } else { 0x83 }, 0],
        };
        let mut p = partition(start * t.own.cylinder(), size, format!("{kind:x}"));
        p.attributes = flags;
        t.slots[i] = Some(p);
    }
    t.own.body = m;
    Ok(())
}

pub(super) fn write(t: &Table) -> Vec<u8> {
    let mut m = t.own.body.clone();
    for (i, slot) in t.slots.iter().enumerate() {
        let p = slot.as_ref();
        // An entry without sectors can have a type all the same.
        if p.is_none() && be32(&m, 448 + 8 * i) == 0 {
            continue;
        }
        let get = |field: fn(&Partition) -> usize| p.map_or(0, field);
        set16(&mut m, 142 + 4 * i, get(|p| usize::from_str_radix(&p.kind, 16).unwrap_or(0)));
        set16(&mut m, 144 + 4 * i, get(|p| p.attributes));
        set32(&mut m, 444 + 8 * i, get(|p| p.start) / t.own.cylinder());
        set32(&mut m, 448 + 8 * i, get(|p| p.size));
    }
    for (at, n) in [(432, 0), (436, 1), (438, 2)] {
        set16(&mut m, at, t.own.shape[n]);
    }
    set16(&mut m, 510, 0);
    let check = sum(&m);
    set16(&mut m, 510, check);
    m
}

/// The numbers of a label that fdisk's expert menu changes, and where they are.
const NUMBERS: [(char, usize); 5] = [('a', 434), ('e', 424), ('i', 430), ('o', 420), ('y', 422)];

impl Table {
    /// One of the numbers of a Sun label: alternate cylinders, extra sectors of a cylinder,
    /// interleave, rotation speed, or physical cylinders, by fdisk's letter for it.
    pub fn sun(&self, letter: char) -> usize {
        let place = NUMBERS.iter().find(|n| n.0 == letter);
        place.map_or(0, |n| be16(&self.own.body, n.1))
    }
    pub fn set_sun(&mut self, letter: char, n: usize) {
        if let Some(place) = NUMBERS.iter().find(|n| n.0 == letter) {
            set16(&mut self.own.body, place.1, n)
        }
    }
    /// Have the third partition of a new Sun label stand for the whole disk, as is the custom.
    pub fn add_sun_whole(&mut self) {
        self.slots[2] = Some(partition(0, self.all(), "5".into()));
    }
    /// The text of a Sun label.
    pub fn sun_text(&self) -> String {
        text(&self.own.body[..128])
    }
    /// Give a Sun label another number of cylinders, heads, or sectors of a track. Its
    /// partitions start in the same cylinders, and so elsewhere: only one without any changes.
    pub fn set_shape(&mut self, which: usize, n: usize) -> Result<()> {
        if self.parts().next().is_some() && which > 0 {
            return Err(Error::other("The partitions start on cylinders, so delete them before you change what a cylinder is."));
        }
        self.own.shape[which] = n;
        if self.scheme == Scheme::Sgi {
            set16(&mut self.own.body, [28, 32, 38][which], n);
        }
        if which > 0 {
            self.own.shape[0] = (self.sectors / self.own.cylinder()).min(65535);
        }
        Ok(())
    }
}

pub(super) fn problems(t: &Table) -> Vec<String> {
    let cylinder = t.own.cylinder();
    let mut found = Vec::new();
    if t.parts().next().is_none() {
        return vec!["No partitions defined.".into()];
    }
    let used: Vec<_> = t.parts().filter(|(i, p)| !t.stands_for_all(i - 1, p)).collect();
    for (i, p) in t.parts().filter(|(_, p)| p.size % cylinder != 0) {
        let _ = p;
        found.push(format!("Partition {i} doesn't end on cylinder boundary."));
    }
    for (k, (i, p)) in used.iter().enumerate() {
        for (j, q) in &used[k + 1..] {
            if p.start <= q.last() && q.start <= p.last() {
                let both = [p.start.max(q.start), p.last().min(q.last())];
                found.push(format!("Partition {i} overlaps with others in sectors {}-{}.", both[0], both[1]));
                let _ = j;
            }
        }
    }
    for (from, to) in t.left(t.first, t.stop()) {
        found.push(format!("Unused gap - sectors {from}-{to}."));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::{image, put};

    /// The label that fdisk 2.41.5 makes with `s` on a disk of 200 MiB.
    #[test]
    fn a_label_is_the_one_that_fdisk_makes() {
        let mut f = image("sun", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Sun, 512).unwrap();
        for (i, (start, size, kind, flags)) in
            [(0, 305235, "83", 0), (305235, 96390, "82", 1), (0, 401625, "5", 0)].into_iter().enumerate()
        {
            t.slots[i] = Some(Partition { attributes: flags, ..partition(start, size, kind.into()) });
        }
        t.save(&mut f).unwrap();
        let m = read(&mut f, 0, 512).unwrap();
        assert_eq!(&m[..34], b"Linux cyl 25 alt 0 hd 255 sec 63\0\0");
        assert_eq!(m[128..152], [0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0x83, 0, 0, 0, 0x82, 0, 1, 0, 5]);
        assert_eq!(m[444..468], [0, 0, 0, 0, 0, 4, 0xa8, 0x53, 0, 0, 0, 0x13, 0, 1, 0x78, 0x86, 0, 0, 0, 0, 0, 6, 0x20, 0xd9]);
        // The same bytes with one more, x at 300, had the checksum 97ca.
        assert_eq!(m[508..], [0xda, 0xbe, 0x97 ^ 0x78, 0xca]);
        let t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!((t.scheme, t.parts().count(), t.sun('o')), (Scheme::Sun, 3, 5400));
        // A disk label with a wrong checksum has nothing that can be believed.
        put(&mut f, 0, 300, b"x");
        let t = Table::load(&mut f).unwrap().unwrap();
        assert!(t.parts().next().is_none() && t.changeable().is_err() && t.notes.len() == 1);
        // A new table of a PC leaves nothing of it.
        Table::new(409600, Scheme::Dos, 512).unwrap().save(&mut f).unwrap();
        assert_eq!(Table::load(&mut f).unwrap().unwrap().scheme, Scheme::Dos);
    }

    #[test]
    fn damage_is_survived() {
        shake("sun-damage", Scheme::Sun, |t| {
            t.slots[0] = Some(partition(0, 16065, "83".into()));
            t.slots[4] = Some(partition(32130, 5000, "82".into()));
        });
    }
}
