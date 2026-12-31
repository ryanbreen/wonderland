//! The volume header of IRIX, in sector 0: big-endian numbers, sixteen partitions, a directory
//! of files in the first partition of type "volume header", and a checksum that makes the sum
//! of all 32-bit words zero. parted calls it dvh.
use super::*;

const MAGIC: [u8; 4] = [0x0b, 0xe5, 0xa9, 0x41];
/// The types of the partition with this header, and of the one that is the whole disk.
pub const HEADER: &str = "0";
pub const VOLUME: &str = "6";
/// What parted calls the type of a file in the directory.
pub const FILE: &str = "file";
/// Which of the marks says where the system is, and which where it swaps.
pub const ROOT: usize = 0;
pub const SWAP: usize = 1;
/// The attribute of a file that the machine starts.
pub const BOOT_FILE: usize = 1;
/// The sectors of the partition with the header.
pub const LENGTH: usize = 4096;
/// Where the directory is, and how many files it has room for.
const FILES: usize = 72;
const MOST: usize = 15;

pub(super) fn is_there(m: &[u8]) -> bool {
    m[..4] == MAGIC
}

fn sum(m: &[u8]) -> usize {
    (0..128).fold(0_u32, |all, i| all.wrapping_add(be32(m, 4 * i) as u32)) as usize
}

pub(super) fn begin(t: &mut Table) {
    let mut m = vec![0; 512];
    m[..4].copy_from_slice(&MAGIC);
    set_text(&mut m[8..24], "/unix");
    let [cylinders, heads, track] = t.own.shape;
    set16(&mut m, 28, cylinders.min(65535));
    set16(&mut m, 32, heads);
    set16(&mut m, 38, track);
    set16(&mut m, 40, t.sector);
    set16(&mut m, 42, 1);
    set32(&mut m, 44, 0x34);
    set32(&mut m, 52, 1);
    t.own.body = m;
    t.own.marks = [0, 1];
}

pub(super) fn load(f: &mut File, t: &mut Table) -> Result<()> {
    let m = read(f, 0, 512)?;
    let heads = be16(&m, 32);
    let track = be16(&m, 38);
    let given = [heads, track];
    let [heads, track] = if given.contains(&0) { GEOMETRY } else { given };
    // The number of cylinders in the label has 16 bits, and that of a large disk more.
    t.own.shape = [t.sectors / (heads * track), heads, track];
    if sum(&m) != 0 {
        t.hidden = Some("the checksum of the SGI volume header is wrong; it can only be replaced by a new table, not changed");
        t.notes.push("Detected an SGI disklabel with wrong checksum. It can only be replaced.".into());
    }
    t.own.marks = [4, 6].map(|at| be16(&m, at));
    for i in 0..16 {
        let [size, start, kind] = [0, 4, 8].map(|at| be32(&m, 312 + 12 * i + at));
        if size > 0 {
            t.slots[i] = Some(partition(start, size, format!("{kind:x}")));
        }
    }
    t.own.body = m;
    Ok(())
}

/// A file of the directory: its first sector, its bytes, and its name.
fn file(m: &[u8], i: usize) -> Option<(usize, usize, String)> {
    let e = &m[FILES + 16 * i..][..16];
    let name = text(&e[..8]);
    (!name.is_empty()).then(|| (be32(e, 8), be32(e, 12), name))
}

/// The sectors of the files, as first ones and ends.
pub(super) fn files(t: &Table) -> Vec<(usize, usize)> {
    let all = (0..MOST).filter_map(|i| file(&t.own.body, i));
    all.filter(|(_, bytes, _)| *bytes > 0).map(|(start, bytes, _)| (start, start + bytes.div_ceil(t.sector))).collect()
}

pub(super) fn write(t: &Table) -> Vec<u8> {
    let mut m = t.own.body.clone();
    for (at, mark) in [(4, t.own.marks[ROOT]), (6, t.own.marks[SWAP])] {
        set16(&mut m, at, mark.min(0xffff));
    }
    for (i, slot) in t.slots.iter().take(16).enumerate() {
        if slot.is_none() && be32(&m, 312 + 12 * i) == 0 {
            continue;
        }
        let values = slot.as_ref().map_or([0; 3], |p| {
            [p.size, p.start, usize::from_str_radix(&p.kind, 16).unwrap_or(0)]
        });
        for (k, value) in values.into_iter().enumerate() {
            set32(&mut m, 312 + 12 * i + 4 * k, value);
        }
    }
    if t.slots.len() > 16 {
        let mut boot = None;
        for (i, slot) in t.slots[16..].iter().enumerate() {
            // The directory counts bytes, of which the last sector may have fewer.
            let had = file(&m, i);
            let e = &mut m[FILES + 16 * i..][..16];
            let Some(p) = slot else {
                // A file without bytes is not shown.
                if had.is_some_and(|had| had.1 > 0) {
                    e.fill(0);
                }
                continue;
            };
            let bytes = match had {
                Some((start, bytes, _)) if start == p.start && bytes.div_ceil(t.sector) == p.size => bytes,
                _ => p.size * t.sector,
            };
            if text(&e[..8]) != p.name {
                e[..8].fill(0);
                e[..p.name.len()].copy_from_slice(p.name.as_bytes());
            }
            set32(e, 8, p.start);
            set32(e, 12, bytes);
            if p.attributes & BOOT_FILE != 0 {
                boot = Some(p.name.clone());
            }
        }
        match boot {
            Some(name) if name == t.boot_file() => {}
            Some(name) => set_text(&mut m[8..24], &name),
            // The machine starts none of the files that were there.
            None if (0..MOST).any(|i| file(&t.own.body, i).is_some_and(|file| file.2 == t.boot_file())) => m[8..24].fill(0),
            None => {}
        }
    }
    set32(&mut m, 504, 0);
    let check = (sum(&m) as u32).wrapping_neg();
    set32(&mut m, 504, check as usize);
    m
}

pub(super) fn validate(t: &Table) -> Result<()> {
    let refuse = |i: usize, what: &str| Err(Error::other(format!("partition {i} {what}")));
    let Some(files) = t.slots.get(16..) else {
        return Ok(());
    };
    let header = t.parts().find(|(i, p)| *i <= 16 && p.kind == HEADER).map(|(_, p)| [p.start, p.last()]);
    let mut taken = Vec::new();
    for (i, p) in files.iter().enumerate().filter_map(|(i, p)| Some((i + 17, p.as_ref()?))) {
        if !(1..=8).contains(&p.name.len()) || p.name.contains('\0') {
            return refuse(i, "needs a name of at most 8 bytes");
        }
        if header.is_none_or(|[first, last]| p.start <= first || p.last() > last) {
            return refuse(i, "is not in the partition with the volume header");
        }
        if p.size * t.sector > u32::MAX as usize {
            return refuse(i, "is too large for a file");
        }
        taken.push([p.start, p.last()]);
    }
    taken.sort_unstable();
    if taken.windows(2).any(|w| w[0][1] >= w[1][0]) {
        return Err(Error::other("overlapping files in the volume header"));
    }
    Ok(())
}

impl Table {
    /// Have the files in the header of an SGI disk as partitions from 17 on, as parted shows
    /// them.
    pub fn show_files(&mut self) {
        if self.scheme != Scheme::Sgi || self.slots.len() > 16 {
            return;
        }
        let m = &self.own.body;
        let boot = text(&m[8..24]);
        let mut found: Vec<_> = (0..MOST)
            .map(|i| {
                let (start, bytes, name) = file(m, i)?;
                let mut p = partition(start, bytes.div_ceil(self.sector), FILE.into());
                p.attributes = usize::from(name == boot) * BOOT_FILE;
                p.name = name;
                (p.size > 0).then_some(p)
            })
            .collect();
        self.slots.append(&mut found);
    }
    /// Give an SGI disk the partitions that IRIX looks for: 9 with the volume header, and 11
    /// that is the whole disk, unless there are some. The numbers of new ones come back.
    pub fn add_sgi_info(&mut self) -> Vec<usize> {
        let mut new = Vec::new();
        for (i, size, kind) in [(10, self.all(), VOLUME), (8, LENGTH, HEADER)] {
            let is_there = self.parts().any(|(_, p)| p.kind == kind);
            if !is_there && self.slots[i].is_none() && size <= self.stop() {
                self.slots[i] = Some(partition(0, size, kind.into()));
                new.push(i + 1);
            }
        }
        new
    }
    /// The names of the files in the header of an SGI disk.
    pub fn file_names(&self) -> Vec<String> {
        match self.scheme {
            Scheme::Sgi => (0..MOST).filter_map(|i| file(&self.own.body, i)).map(|file| file.2).collect(),
            _ => Vec::new(),
        }
    }
    /// The name of the file that an SGI machine starts.
    pub fn boot_file(&self) -> String {
        text(&self.own.body[8..24])
    }
    pub fn set_boot_file(&mut self, name: &str) -> Result<()> {
        if name.len() > 15 || name.contains('\0') {
            return Err(Error::other("the name of the boot file can have 15 bytes at most"));
        }
        set_text(&mut self.own.body[8..24], name);
        Ok(())
    }
    /// The physical cylinders, the extra sectors of a cylinder, and the interleave.
    pub fn sgi_shape(&self) -> [usize; 3] {
        let m = &self.own.body;
        [be16(m, 28), usize::from(m[27]), be16(m, 42)]
    }
}

pub(super) fn problems(t: &Table) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    if t.parts().next().is_none() {
        return vec!["No partitions defined.".into()];
    }
    if !matches!(&t.slots[10], Some(p) if p.kind == VOLUME && p.start == 0 && p.size >= t.stop()) {
        found.push("Partition 11 should cover the entire disk.".into());
    }
    let used: Vec<_> = t.parts().filter(|(i, p)| *i <= 16 && !t.stands_for_all(i - 1, p)).collect();
    for (k, (i, p)) in used.iter().enumerate() {
        for (j, q) in &used[k + 1..] {
            if p.start <= q.last() && q.start <= p.last() {
                found.push(format!("Partition {i}: overlaps partition {j}."));
            }
        }
    }
    for (from, to) in t.left(t.first, t.stop()) {
        found.push(format!("Unused gap of {:8} sectors: sectors {from:8}-{}", to - from, to - 1));
    }
    let marked = |mark: usize| t.slots.get(t.own.marks[mark]).and_then(Option::as_ref);
    if marked(ROOT).is_none() {
        found.push("The boot partition does not exist.".into());
    }
    match marked(SWAP) {
        None => found.push("The swap partition does not exist.".into()),
        Some(p) if !matches!(p.kind.as_str(), "3" | "82") => {
            found.push("The swap partition has no swap type.".into())
        }
        _ => {}
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::{image, put};

    /// The label that fdisk 2.41.5 makes with `G` on a disk of 200 MiB.
    #[test]
    fn a_header_is_the_one_that_fdisk_makes() {
        let mut f = image("sgi", 409600, |_| ());
        let mut t = Table::new(409600, Scheme::Sgi, 512).unwrap();
        assert_eq!(t.add_sgi_info(), [11, 9]);
        t.save(&mut f).unwrap();
        let m = read(&mut f, 0, 512).unwrap();
        let words = |at: usize, n: usize| -> Vec<usize> { (0..n).map(|i| be32(&m, at + 4 * i)).collect() };
        assert_eq!(words(0, 5), [0x0be5a941, 1, 0x2f756e69, 0x78000000, 0]);
        assert_eq!(words(28, 7), [0x190000, 0xff0000, 0x3f, 0x2000001, 0x34, 0, 1]);
        assert_eq!(words(312 + 12 * 8, 3), [4096, 0, 0]);
        assert_eq!(words(312 + 12 * 10, 3), [401625, 0, 6]);
        assert_eq!(sum(&m), 0);
        // A file in the header, which parted 3.6 wrote with these bytes.
        put(&mut f, 0, 72, b"ext2\0\xff\0\0\0\0\x07\xa1\0\x07\xa2\0");
        let m = read(&mut f, 0, 512).unwrap();
        put(&mut f, 0, 504, &(be32(&m, 504) as u32).wrapping_sub(sum(&m) as u32).to_be_bytes());
        let mut t = Table::load(&mut f).unwrap().unwrap();
        assert!(t.changeable().is_ok());
        t.show_files();
        let p = t.slots[16].clone().unwrap();
        assert_eq!((p.start, p.size, p.name.as_str()), (1953, 977, "ext2"));
        t.slots[16].as_mut().unwrap().start = 4000;
        assert!(t.validate().is_err());
        // One whose checksum is wrong is shown only.
        put(&mut f, 0, 300, b"x");
        let t = Table::load(&mut f).unwrap().unwrap();
        assert!(t.parts().count() == 2 && t.changeable().is_err() && t.notes.len() == 1);
        // A new table of a PC leaves nothing of it.
        Table::new(409600, Scheme::Dos, 512).unwrap().save(&mut f).unwrap();
        assert_eq!(Table::load(&mut f).unwrap().unwrap().scheme, Scheme::Dos);
    }

    #[test]
    fn damage_is_survived() {
        shake("sgi-damage", Scheme::Sgi, |t| {
            t.add_sgi_info();
            t.slots[0] = Some(partition(16065, 16065, "a".into()));
        });
    }
}
