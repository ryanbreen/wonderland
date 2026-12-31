//! The tables of machines that are no PCs: the disk labels of SunOS and the BSDs, the volume
//! header of IRIX, the Apple partition map, the rigid disk block of the Amiga, the root sector
//! of the Atari, and the table of the PC-98. A table is kept as the sectors that it was read
//! from. A change goes into them, so that what this does not know about stays. One that does
//! not hold together is shown as far as it goes, and never written.
//!
//! The layouts are those of tables that fdisk 2.41.5 and parted 3.6 made, with one field changed
//! at a time.
use super::{
    invalid, read,
    save::{in_the_way, Old, Piece, Step},
    Partition, Scheme, Table,
};
use bu_uuid::Uuid;
use std::{
    fs::File,
    io::{Error, Result},
};

mod amiga;
mod atari;
mod bsd;
mod headers;
mod mac;
mod pc98;
mod sgi;
mod sun;
pub use atari::{LOGICAL, START};
pub use bsd::Drive;
pub use headers::Headers;
pub use mac::{BOOTSTRAP, MAP};
pub use pc98::HIDDEN;
pub use sgi::{BOOT_FILE, HEADER, LENGTH as HEADER_LENGTH, ROOT, SWAP, VOLUME};
pub(super) use sun::OLD;
pub use sun::{READ_ONLY, UNMOUNTABLE};

/// The heads of a disk and the sectors of a track, as fdisk gives them to every disk.
pub(crate) const GEOMETRY: [usize; 2] = [255, 63];

/// What a table has that is neither DOS nor GPT.
#[derive(Clone, Default)]
pub struct Own {
    /// The sectors of the table.
    body: Vec<u8>,
    /// The byte of the disk where they start.
    at: usize,
    /// The place of a BSD label in them, or the sector of the block of an Amiga's disk. For an
    /// Atari it tells that code to start from is where more entries could be.
    label: usize,
    /// The sectors of the blocks of an Amiga's partitions, in the order of their list.
    blocks: Vec<usize>,
    /// The partition of an Atari that holds the logical ones.
    outer: Option<Partition>,
    /// Cylinders, heads, and sectors of a track.
    pub shape: [usize; 3],
    /// The first and the last sector of the partition that a BSD label is in.
    pub slice: Option<[usize; 2]>,
    /// The sector of the disk that a BSD label counts from.
    pub base: usize,
    /// Why nobody can tell where the partitions of a BSD label are. They stay where they are.
    pub adrift: Option<&'static str>,
    /// The partition, counted from 0, that a new label has by itself, and that a line of a
    /// script for it replaces.
    pub made: Option<usize>,
    /// Fields of the label come from a script, also those of partitions that are to come.
    is_given: bool,
    /// The partitions, counted from 0, that an SGI table starts from and swaps on. Another
    /// number than one of a partition stands for none.
    pub marks: [usize; 2],
}
impl Own {
    pub fn cylinder(&self) -> usize {
        (self.shape[1] * self.shape[2]).max(1)
    }
}

fn be16(b: &[u8], at: usize) -> usize {
    u16::from_be_bytes([b[at], b[at + 1]]).into()
}
fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize
}
fn set16(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 2].copy_from_slice(&(n as u16).to_be_bytes())
}
fn set32(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 4].copy_from_slice(&(n as u32).to_be_bytes())
}
/// The text before the first zero.
fn text(b: &[u8]) -> String {
    let end = b.iter().position(|b| *b == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}
/// Put a text into a field, with a zero behind it.
fn set_text(field: &mut [u8], text: &str) {
    field.fill(0);
    let most = field.len() - 1;
    for (to, from) in field[..most].iter_mut().zip(text.bytes()) {
        *to = from
    }
}

fn partition(start: usize, size: usize, kind: String) -> Partition {
    Partition {
        start,
        size,
        kind,
        boot: false,
        uuid: Uuid([0; 16]),
        name: String::new(),
        attributes: 0,
        entry: None,
    }
}

/// The first sector that such a table, or that of a PC, leaves to partitions.
pub(super) fn first(scheme: Scheme) -> usize {
    usize::from(!matches!(scheme, Scheme::Sun | Scheme::Sgi | Scheme::Bsd))
}

pub(super) fn slots(scheme: Scheme) -> usize {
    match scheme {
        Scheme::Sun => 8,
        Scheme::Sgi | Scheme::Bsd => 16,
        Scheme::Mac => mac::ENTRIES,
        Scheme::Amiga => amiga::SLOTS,
        Scheme::Pc98 => pc98::SLOTS,
        _ => 4,
    }
}

/// The kind of the table on this disk, if it is one of KINDS, by its marks. Those of a DOS table
/// are not looked at, but for one that has partitions where a BSD label could be too.
pub(super) fn find(f: &mut File, sector: usize, sectors: usize, kinds: &[Scheme]) -> Result<Option<Scheme>> {
    let m = read(f, 0, 512)?;
    let is_dos = m[510..] == [85, 170];
    let has_parts = is_dos && m[446..510].iter().any(|b| *b != 0);
    for &kind in kinds {
        let found = match kind {
            Scheme::Sun => sun::is_there(&m) && (sun::is_good(&m) || !is_dos),
            Scheme::Sgi => sgi::is_there(&m),
            Scheme::Bsd => !has_parts && bsd::place(f, 0, sector, sectors)?.is_some(),
            Scheme::Mac => mac::is_there(f, sector)?,
            Scheme::Amiga => !has_parts && amiga::place(f, sector, sectors)?.is_some(),
            Scheme::Pc98 => pc98::is_there(&m),
            Scheme::Atari => atari::is_there(&m, sectors),
            _ => false,
        };
        if found {
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

/// Whether a table has its mark where others have what a machine starts from.
pub(super) fn is_in_start(f: &mut File, sector: usize) -> Result<bool> {
    let m = read(f, 0, 512)?;
    let is_label = sgi::is_there(&m) || m[bsd::SPARE..bsd::SPARE + 4] == bsd::MAGIC || pc98::is_there(&m);
    Ok(is_label || mac::is_there(f, sector)?)
}

/// The bytes behind the first sector that mark one of these tables: the first one, and how many.
pub(super) fn marks(f: &mut File, sector: usize, sectors: usize) -> Result<Vec<[usize; 2]>> {
    let mut found: Vec<_> = amiga::places(f, sector, sectors)?.into_iter().map(|at| [at * sector, 4]).collect();
    let second = read(f, sector, 512)?;
    if second[..4] == bsd::MAGIC || &second[..2] == b"PM" {
        found.push([sector, 512]);
    }
    Ok(found)
}

/// These sectors without the marks of a table, wherever its kind has them.
fn hide(f: &mut File, sector: usize, gates: &[usize]) -> Result<Vec<Piece>> {
    let mut found = Vec::new();
    for at in gates {
        let mut m = read(f, at * sector, sector)?;
        m[..8].fill(0);
        m[510..512].fill(0);
        found.push((at * sector, m));
    }
    Ok(found)
}

impl Table {
    /// Make a new table as `shape` does, but for a Sun label, which counts cylinders with 16
    /// bits, with larger ones if the disk needs them.
    pub(super) fn shape_near(&mut self, [mut heads, mut track]: [usize; 2]) -> Result<()> {
        while self.scheme == Scheme::Sun && self.sectors / (heads * track) > 65535 {
            match track {
                0..32768 => track *= 2,
                _ => heads *= 2,
            }
        }
        self.shape([heads, track])
    }

    /// Make a table that is new, and has no partitions, for a disk with this many heads, and
    /// sectors of a track.
    pub fn shape(&mut self, [heads, track]: [usize; 2]) -> Result<()> {
        self.own.shape = [self.sectors / (heads * track), heads, track];
        self.last = self.sectors - 1;
        match self.scheme {
            Scheme::Sun => sun::begin(self),
            Scheme::Sgi => sgi::begin(self),
            Scheme::Bsd => bsd::begin(self),
            Scheme::Mac => mac::begin(self)?,
            Scheme::Amiga => amiga::begin(self)?,
            Scheme::Pc98 => pc98::begin(self)?,
            Scheme::Atari => atari::begin(self)?,
            _ => return Err(invalid()),
        }
        Ok(())
    }

    pub(super) fn load_foreign(f: &mut File, scheme: Scheme, sectors: usize, sector: usize) -> Result<Self> {
        let mut t = Self::empty(sectors, scheme, sector)?;
        t.loaded = true;
        t.last = sectors - 1;
        match scheme {
            Scheme::Sun => sun::load(f, &mut t)?,
            Scheme::Sgi => sgi::load(f, &mut t)?,
            Scheme::Bsd => bsd::load(f, &mut t, 0)?,
            Scheme::Mac => mac::load(f, &mut t)?,
            Scheme::Amiga => amiga::load(f, &mut t)?,
            Scheme::Atari => atari::load(f, &mut t)?,
            Scheme::Pc98 => {
                t.own.shape = [sectors / (GEOMETRY[0] * GEOMETRY[1]), GEOMETRY[0], GEOMETRY[1]];
                pc98::load(f, &mut t)?
            }
            _ => return Err(invalid()),
        }
        Ok(t)
    }

    /// The first sector behind the label and the code to start from that belongs to it. No
    /// partition starts before it by default.
    ///
    /// NetBSD's disklabel(5) has a field for the size of the boot area at the start, which is 8192
    /// bytes, and FreeBSD's bsdlabel(8) says that the first 16 sectors are reserved. On a Sun and
    /// on an SGI disk the label is in the first sector, and what starts the machine behind it.
    pub fn free_from(&self) -> usize {
        let boot = 8192_usize.div_ceil(self.sector);
        match self.scheme {
            Scheme::Bsd => {
                let start = self.own.slice.map_or(0, |slice| slice[0]);
                let label = self.own.at / self.sector + 1 - self.own.base;
                self.first.max(start + boot).max(label)
            }
            Scheme::Sun => self.first.max(boot),
            Scheme::Sgi => self.first.max(1),
            _ => self.first,
        }
    }
    /// The files in the volume header of an SGI disk, as first sectors and ends.
    pub(super) fn files(&self) -> Vec<(usize, usize)> {
        match self.scheme {
            Scheme::Sgi => sgi::files(self),
            _ => Vec::new(),
        }
    }
    /// Whether a sector is one of the label, or of what belongs to it.
    pub fn is_own(&self, at: usize) -> bool {
        at < self.free_from() || self.files().iter().any(|(from, to)| (*from..*to).contains(&at))
    }
    /// Whether a partition in slot I can start in such a sector, since the system that the
    /// table is of does so itself, and leaves the label alone.
    pub fn may_cover(&self, i: usize, p: &Partition) -> bool {
        let start = self.own.slice.map_or(0, |slice| slice[0]);
        self.stands_for_all(i, p)
            || match self.scheme {
                Scheme::Bsd => i == 0 && p.start == start,
                Scheme::Sgi => i == 8 && p.kind == sgi::HEADER && p.start == 0,
                // Oracle's guides have root file systems there, which spare the first block.
                Scheme::Sun => p.start == 0,
                _ => false,
            }
    }
    /// What to know about partition I, counted from 1, that starts in the label's sectors.
    pub fn warning(&self, i: usize) -> Option<String> {
        let p = self.slots.get(i - 1)?.as_ref().filter(|p| self.is_own(p.start))?;
        let what = match self.scheme {
            Scheme::Sun => "the Sun disk label and the boot block are",
            Scheme::Sgi => "the SGI volume header is",
            Scheme::Bsd => "the BSD disk label and its boot code are",
            _ => return None,
        };
        let name = match self.scheme {
            Scheme::Bsd => char::from(b'a' + (i - 1) as u8).to_string(),
            _ => i.to_string(),
        };
        Some(format!("Partition {name} starts at sector {}, where {what}. Swap space and most file systems overwrite what is there.", p.start))
    }
    /// Whether the sectors of a partition are not free for others. One that stands for the
    /// whole disk leaves them, but for that of a BSD label with a type, which has a file system.
    pub fn takes_room(&self, i: usize, p: &Partition) -> bool {
        !self.stands_for_all(i, p) || self.scheme == Scheme::Bsd && p.kind != "0"
    }

    /// Whether a partition stands for the whole disk, or for free space, and may overlap others.
    pub fn stands_for_all(&self, i: usize, p: &Partition) -> bool {
        match self.scheme {
            Scheme::Sun => matches!(p.kind.as_str(), "0" | "5"),
            Scheme::Sgi => p.kind == sgi::VOLUME,
            // parted's label has no such custom, but that of a BSD system has it here too.
            Scheme::Bsd if self.own.label != 0 => matches!(i, 2 | 3) && p.start == 0 && p.size >= self.all(),
            // The fourth one is the whole disk, where the third one is only a part of it.
            Scheme::Bsd if self.own.slice == Some([p.start, p.last()]) => true,
            Scheme::Bsd => i == 2 || i == 3 && p.kind == "0" && p.start == 0 && p.size >= self.all(),
            _ => false,
        }
    }

    pub(super) fn validate_foreign(&self) -> Result<()> {
        self.changeable()?;
        if self.own.adrift.is_some() {
            return bsd::validate(self);
        }
        let wrong = |i: usize, what: &str| Err(Error::other(format!("partition {i} {what}")));
        let most = u32::MAX as usize;
        let mut taken = Vec::new();
        for (i, p) in self.parts() {
            if p.size == 0 {
                return wrong(i, "has no sectors");
            }
            if p.start.max(p.size) > most {
                return wrong(i, "is larger, or starts further on, than such a table can say");
            }
            if self.scheme == Scheme::Sun && p.start % self.own.cylinder() != 0 {
                return wrong(i, "does not start on a cylinder");
            }
            if self.stands_for_all(i - 1, p) {
                continue;
            }
            // A BSD label can also name partitions of the DOS table around it.
            if self.own.slice.is_some_and(|[first, last]| p.start > last || p.last() < first) {
                match p.last() < self.sectors {
                    true => continue,
                    false => return wrong(i, "ends after the disk"),
                }
            }
            if p.start < self.first {
                return wrong(i, "starts before the first sector that the table can use");
            }
            if p.start > self.last || p.size > self.last - p.start + 1 {
                return wrong(i, "ends after the last sector that the table can use");
            }
            // The files in the header of an SGI disk are in one of the partitions.
            if self.scheme != Scheme::Sgi || i <= 16 {
                taken.push((p.start, p.start + p.size));
            }
        }
        taken.sort_unstable();
        if taken.windows(2).any(|w| w[0].1 > w[1].0) {
            return Err(Error::other("overlapping partitions"));
        }
        match self.scheme {
            Scheme::Sgi => sgi::validate(self),
            Scheme::Bsd => bsd::validate(self),
            Scheme::Mac => mac::validate(self),
            Scheme::Amiga => amiga::validate(self),
            Scheme::Pc98 => pc98::validate(self),
            Scheme::Atari => atari::validate(self),
            _ => Ok(()),
        }
    }

    /// The sectors of the table as they are to be. A table that was read changes only where
    /// its partitions do.
    pub(super) fn body(&self) -> Result<Vec<u8>> {
        Ok(match self.scheme {
            Scheme::Sun => sun::write(self),
            Scheme::Sgi => sgi::write(self),
            Scheme::Bsd => bsd::write(self),
            Scheme::Mac => mac::write(self)?,
            Scheme::Amiga => amiga::write(self)?,
            Scheme::Pc98 => pc98::write(self)?,
            Scheme::Atari => atari::write(self)?,
            _ => return Err(invalid()),
        })
    }

    /// The sectors besides the table's own that lead to its partitions.
    pub(super) fn records(&self, f: &mut File, old: &Old) -> Result<Vec<Step>> {
        match self.scheme {
            Scheme::Atari => atari::plan(f, self, old),
            _ => Ok(Vec::new()),
        }
    }

    /// The sectors that this table is read from, as first ones and ends.
    pub(super) fn needed(&self) -> Vec<[usize; 2]> {
        let first = self.own.at / self.sector;
        match self.scheme {
            Scheme::Amiga => self.own.blocks.iter().chain([&self.own.label]).map(|at| [*at, at + 1]).collect(),
            Scheme::Mac => vec![[0, mac::count(&self.own.body, self.sector) + 1]],
            // The list of bad sectors behind it says nothing of partitions.
            Scheme::Atari => vec![[0, 1]],
            _ => vec![[first, first + self.own.body.len().div_ceil(self.sector)]],
        }
    }

    /// The sector with the mark that this table is found by.
    pub(super) fn gate(&self) -> usize {
        match self.scheme {
            Scheme::Amiga => self.own.label,
            _ => self.own.at / self.sector,
        }
    }

    /// The entries of an Apple partition map.
    pub(super) fn entries(&self) -> Option<usize> {
        (self.scheme == Scheme::Mac).then(|| mac::count(&self.own.body, self.sector))
    }

    /// The order in which the changed sectors of the table go to the disk. Of a new one, first
    /// go those that nobody reads yet, then the marks that it is found by, and last of these the
    /// one that takes the mark of the old table away. What the new one does not read follows.
    /// Where the old table is read from a sector that has to go before that, its mark goes first.
    pub(super) fn order(&self, f: &mut File, old: &Old, sectors: Step) -> Result<Vec<Step>> {
        let size = self.sector;
        // One sector changes as a whole.
        if sectors.len() < 2 {
            return Ok(vec![sectors]);
        }
        let body = self.body()?;
        let (mut marks, others) = match (self.scheme, old.map) {
            (Scheme::Mac, Some(count)) => return mac::order(f, self, &body, count, sectors),
            (Scheme::Amiga, _) if self.loaded => return Ok(amiga::order(self, &body, sectors)),
            _ if self.loaded => return Ok(vec![sectors]),
            (Scheme::Mac, None) => (vec![1, 0], (2..=mac::count(&body, size)).collect()),
            // The label is not looked for behind a DOS table with partitions.
            (Scheme::Amiga, _) => (vec![self.own.label, 0], amiga::chain(self, &body)),
            (Scheme::Bsd, _) if self.gate() == 1 => (vec![1, 0], Vec::new()),
            (Scheme::Pc98, _) => (vec![0], vec![1]),
            _ => (vec![self.gate()], Vec::new()),
        };
        if let Some(i) = marks.iter().position(|at| old.gates.contains(at)) {
            let gate = marks.remove(i);
            marks.push(gate);
        }
        let (mut first, mut rest) = (Step::new(), Step::new());
        let mut last = vec![Step::new(); marks.len()];
        for piece in sectors {
            let at = piece.0 / size;
            match marks.iter().position(|mark| *mark == at) {
                Some(i) => last[i].push(piece),
                None if others.contains(&at) => first.push(piece),
                None => rest.push(piece),
            }
        }
        let mut before = first.iter().chain(last[..marks.len() - 1].iter().flatten());
        let mut hidden = Step::new();
        if before.any(|piece| old.needs(piece, size)) {
            hidden = hide(f, size, &old.gates)?;
            // Both can have the same mark there, which comes back then.
            for (at, step) in marks.iter().zip(&mut last) {
                if step.is_empty() && old.gates.contains(at) {
                    step.push((at * size, read(f, at * size, size)?));
                }
            }
        }
        Ok([vec![hidden, first], last, vec![rest]].concat())
    }

    /// The sectors that the table takes: the first, and how many.
    pub(super) fn run(&self) -> [u64; 2] {
        [self.own.at / self.sector, self.own.body.len().div_ceil(self.sector)].map(|n| n as u64)
    }

    /// The bytes that the table takes on the disk: where they start, and how many.
    pub fn place(&self) -> (usize, usize) {
        (self.own.at, self.own.body.len())
    }

    /// The multiple of sectors that new partitions start at.
    pub fn step(&self) -> usize {
        match self.scheme {
            Scheme::Sun | Scheme::Sgi | Scheme::Amiga | Scheme::Pc98 => self.own.cylinder(),
            Scheme::Bsd => 1,
            _ => self.grain(),
        }
    }

    /// The sectors of all whole cylinders, or of a disk without any.
    fn all(&self) -> usize {
        match self.own.shape[0] * self.own.cylinder() {
            0 => self.sectors,
            all => all.min(self.sectors).min(u32::MAX as usize / self.own.cylinder() * self.own.cylinder()),
        }
    }

    /// Where a new partition can start, with the sectors that it can have from there on.
    pub fn areas(&self) -> Vec<(usize, usize)> {
        let step = self.step();
        // The header of an SGI disk has a partition of its own.
        let least = if self.scheme == Scheme::Sgi { sgi::LENGTH } else { 0 };
        let areas = self.left(self.free_from(), self.stop()).into_iter();
        areas
            .map(|(from, to)| (from.max(least).next_multiple_of(step), to))
            .filter_map(|(from, to)| Some((from, to.checked_sub(from).filter(|n| *n > 0)?)))
            .collect()
    }

    /// The type of a new partition in slot I.
    pub fn usual_kind(&self, i: usize) -> &'static str {
        match self.scheme {
            Scheme::Sun => "83",
            Scheme::Sgi if i == 8 => sgi::HEADER,
            Scheme::Sgi if i == 10 => sgi::VOLUME,
            Scheme::Sgi => "a",
            Scheme::Bsd => "0",
            Scheme::Gpt => "0FC63DAF-8483-4772-8E79-3D69D8477DE4",
            _ => "83",
        }
    }

    /// The sectors that a partition in slot I takes by custom, whatever is there: the first,
    /// and how many.
    pub fn usual_place(&self, i: usize, p: &Partition) -> Option<(usize, usize)> {
        match self.own.slice {
            Some([first, last]) if self.stands_for_all(i, p) => Some((first, last + 1 - first)),
            _ if self.stands_for_all(i, p) => Some((0, self.all())),
            None if self.scheme == Scheme::Sgi && i == 8 && p.kind == sgi::HEADER => Some((0, sgi::LENGTH.min(self.sectors))),
            _ => None,
        }
    }

    /// The flags of the partition in slot I, as fdisk shows them and as a script has them.
    pub fn flags(&self, i: usize) -> String {
        let Some(Some(p)) = self.slots.get(i) else {
            return String::new();
        };
        match self.scheme {
            Scheme::Sun if p.attributes & (UNMOUNTABLE | READ_ONLY) != 0 => {
                let flag = |bit, letter| if p.attributes & bit != 0 { letter } else { ' ' };
                [flag(UNMOUNTABLE, 'u'), flag(READ_ONLY, 'r')].iter().collect()
            }
            Scheme::Sgi if self.own.marks[ROOT] == i => "boot".into(),
            Scheme::Sgi if self.own.marks[SWAP] == i => "swap".into(),
            _ => String::new(),
        }
    }
    /// Give the partition in slot I these flags.
    pub fn set_flags(&mut self, i: usize, text: &str) -> Result<()> {
        let wrong = || Error::other(format!("'{}' is no flag of a {} partition", text.escape_debug(), self.label()));
        match self.scheme {
            Scheme::Sun => {
                let mut flags = 0;
                for letter in text.chars().filter(|c| !c.is_whitespace()) {
                    flags |= match letter {
                        'u' => UNMOUNTABLE,
                        'r' => READ_ONLY,
                        _ => return Err(wrong()),
                    };
                }
                let p = self.slots.get_mut(i).and_then(Option::as_mut).ok_or_else(invalid)?;
                p.attributes = p.attributes & !(UNMOUNTABLE | READ_ONLY) | flags;
            }
            Scheme::Sgi => {
                let mark = match text.trim() {
                    "boot" => ROOT,
                    "swap" => SWAP,
                    "" => {
                        self.own.marks.iter_mut().filter(|mark| **mark == i).for_each(|mark| *mark = 0xffff);
                        return Ok(());
                    }
                    _ => return Err(wrong()),
                };
                self.own.marks[mark] = i;
            }
            _ => return Err(wrong()),
        }
        Ok(())
    }

    /// The sector behind the last whole cylinder, where the default for the end of a partition
    /// is, or behind the disk. These tables count sectors with 32 bits.
    pub fn stop(&self) -> usize {
        let ([cylinders, ..], cylinder) = (self.own.shape, self.own.cylinder());
        match self.scheme {
            Scheme::Dos | Scheme::Gpt => self.last + 1,
            Scheme::Sun | Scheme::Sgi if cylinders > 0 => {
                (cylinders * cylinder).min(self.last + 1).min(u32::MAX as usize / cylinder * cylinder)
            }
            _ => (self.last + 1).min(u32::MAX as usize),
        }
    }

    /// What a check finds wrong with such a table.
    pub(super) fn problems_of_foreign(&self) -> Vec<String> {
        match self.scheme {
            Scheme::Sun => sun::problems(self),
            Scheme::Sgi => sgi::problems(self),
            _ => Vec::new(),
        }
    }

    /// The areas from sector AT up to END that no partition has, as first sectors and ends.
    fn left(&self, mut at: usize, end: usize) -> Vec<(usize, usize)> {
        let mut used: Vec<_> = self
            .parts()
            .filter(|(i, p)| p.size > 0 && self.takes_room(i - 1, p))
            .map(|(_, p)| (p.start, p.start + p.size))
            .chain(self.files())
            .collect();
        used.sort_unstable();
        used.push((end, end));
        let mut found = Vec::new();
        for (start, stop) in used {
            if start.min(end) > at {
                found.push((at, start.min(end)))
            }
            at = at.max(stop);
        }
        found
    }
}

/// Damage a table at random, and read it again. Whatever comes of it, it ends, and what can be
/// written comes back the same.
#[cfg(test)]
fn shake(name: &str, scheme: Scheme, fill: impl Fn(&mut Table)) {
    use crate::{list::tests::image, write};
    let mut f = image(name, 409600, |_| ());
    let mut t = Table::new(409600, scheme, 512).unwrap();
    fill(&mut t);
    t.save(&mut f).unwrap();
    let whole = read(&mut f, 0, 64 * 512).unwrap();
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = |most: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as usize % most
    };
    let used: Vec<_> = (0..whole.len()).filter(|at| whole[*at] != 0).collect();
    let (mut kept, mut refused) = (0, 0);
    for _ in 0..1000 {
        let mut b = whole.clone();
        for _ in 0..=random(3) {
            let near = used[random(used.len())] + random(8);
            b[near.min(whole.len() - 1)] = [0, 1, 0x7f, 0x80, 0xff, random(256) as u8][random(6)];
        }
        write(&mut f, 0, &b).unwrap();
        let Ok(Some(t)) = Table::load_of(&mut f, 512, &[scheme]) else {
            refused += 1;
            continue;
        };
        t.problems();
        if t.check(&mut f).is_err() {
            refused += 1;
            continue;
        }
        t.save(&mut f).unwrap();
        let again = Table::load_of(&mut f, 512, &[scheme]).unwrap().unwrap();
        let parts = |t: &Table| -> Vec<_> { t.parts().map(|(i, p)| (i, p.start, p.size, p.kind.clone())).collect() };
        assert_eq!(parts(&t), parts(&again));
        kept += 1;
    }
    assert!(kept > 20 && refused > 20, "{kept} {refused}");
}
