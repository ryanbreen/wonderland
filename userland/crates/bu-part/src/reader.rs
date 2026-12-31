//! What a disk has: its table, or whatever else is there. Who shows a disk, and who asks
//! before a new table takes its place, are told the same.
use crate::{gpt, Partition, Scheme, Table};
use bu_probe::Signature;
use std::{
    fs::File,
    io::{Read, Result, Seek, SeekFrom},
};

pub struct Reading {
    pub table: Option<Table>,
    /// The kind of a table that is not read here.
    pub other: Option<&'static str>,
    /// Why the table cannot be used, although there is something of one.
    pub damage: Option<Damage>,
    /// The file system that starts with the disk, as parted names it.
    pub system: Option<&'static str>,
    /// Everything with a mark of its own, the tables included.
    pub found: Vec<Signature>,
    /// Whether the text is there that parted leaves on a disk without a table.
    pub is_marked: bool,
    /// Whether the sectors that a new table takes have only zeros.
    is_empty: bool,
    state: State,
    remains: Vec<Run>,
}

/// Why there is no table to be used.
#[derive(Debug, PartialEq)]
pub enum Damage {
    /// Neither copy of a GPT is whole.
    Corrupt,
    /// The MBR has the entry that stands for a GPT, and there is none.
    Missing,
    /// The reason in words.
    Because(String),
}

/// The sectors of a table with what is in them: the byte where each part starts, and its bytes.
pub type State = Vec<(u64, Vec<u8>)>;

/// A sector, and how many from there on.
pub type Run = [u64; 2];

/// What a new table clears where there is no old one, at the start of the disk. The first
/// bytes of a file system are there.
const START: usize = 19;

fn bytes(f: &mut File, sector: usize, [from, count]: Run) -> Result<(u64, Vec<u8>)> {
    let at = from * sector as u64;
    let mut bytes = Vec::new();
    f.seek(SeekFrom::Start(at))?;
    f.take(count * sector as u64).read_to_end(&mut bytes)?;
    Ok((at, bytes))
}

impl Reading {
    /// What is on the disk now, where a table is one of these kinds. An error is one of the
    /// disk itself.
    pub fn read(f: &mut File, kinds: &[Scheme]) -> Result<Self> {
        let sector = bu_probe::sector(f)? as usize;
        let size = bu_probe::size(f)?;
        let sectors = size as usize / sector;
        let mut damage = None;
        let table = match Table::load_of(f, sector, kinds) {
            Ok(table) => table,
            Err(e) if e.raw_os_error().is_some() => return Err(e),
            Err(e) => {
                damage = Some(match gpt::is_corrupt(f, sectors, sector)? {
                    true => Damage::Corrupt,
                    false => Damage::Because(e.to_string()),
                });
                None
            }
        };
        let is_table = table.is_some() || damage.is_some();
        // That of a PC-98 ends as a DOS table does.
        let is_dos = table.as_ref().is_some_and(Table::is_dos);
        let other = other_kind(f)?.filter(|kind| !is_table || is_dos && *kind == "pc98");
        if let Some(why) = table.as_ref().and_then(|t| t.hidden) {
            damage = Some(Damage::Because(why.into()));
        } else if table.as_ref().is_some_and(|t| t.is_dos() && t.is_protective()) {
            // The mark of a GPT that is not there. Who changes this table could still lose one.
            damage = Some(Damage::Missing);
        }
        let (_, start) = bytes(f, 1, [0, 22])?;
        let mut reading = Self {
            is_marked: start == b"GNU Parted Loopback 0\0",
            system: bu_probe::system(f, 0, size)?,
            found: bu_probe::identify(f)?,
            table,
            other,
            damage,
            is_empty: false,
            state: Vec::new(),
            remains: Vec::new(),
        };
        if sectors >= 2 {
            reading.is_empty = is_empty(f, sectors, sector)?;
            reading.state = reading.sectors_of_table(f, sectors, sector)?;
            reading.remains = reading.remaining(f, sectors, sector)?;
        }
        Ok(reading)
    }

    /// Whether one file system has the whole disk. The boot sector of some ends as a table does.
    pub fn is_whole(&self) -> bool {
        let boots = matches!(self.system, Some("fat12" | "fat16" | "fat32" | "ntfs"));
        match &self.table {
            Some(t) => t.is_dos() && boots && t.parts().all(|(_, p)| p.start == 0),
            None => {
                self.other.is_none()
                    && self.damage.is_none()
                    && (self.is_marked || self.system.is_some())
            }
        }
    }

    /// Whether nothing is there that a new table would hide or destroy. What cannot be told
    /// counts as something.
    pub fn is_blank(&self) -> bool {
        let is_nothing = self.table.is_none() && self.other.is_none() && self.damage.is_none();
        is_nothing && !self.is_marked && self.found.is_empty() && self.is_empty
    }

    /// What is odd or damaged about the table, in words.
    pub fn warnings(&self) -> Vec<String> {
        let Some(table) = &self.table else {
            return Vec::new();
        };
        let mut all = table.notes.clone();
        if table.odd && all.is_empty() {
            all.push("The boot records of the logical partitions are damaged.".into());
        }
        if table.is_dos() {
            all.extend(table.problems());
        }
        all
    }

    /// What tells whether someone has changed the table since.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The sectors that only the old table used, for a new one to clear. None of them is in a
    /// partition.
    pub fn remains(&self) -> &[Run] {
        &self.remains
    }

    fn sectors_of_table(&self, f: &mut File, sectors: usize, sector: usize) -> Result<State> {
        let last = sectors as u64 - 1;
        let runs = match &self.table {
            Some(t) if t.is_gpt() => {
                let low = t.low() as u64;
                vec![[0, low], [t.sectors as u64 + 1 - low, low - 1]]
            }
            Some(t) if !t.is_dos() => {
                let records = t.chain.iter().filter(|at| **at < sectors);
                let records = records.map(|at| [*at as u64, 1]);
                [[0, 2], t.run()].into_iter().chain(records).collect()
            }
            Some(t) => {
                let outer = t
                    .parts()
                    .filter(|(i, p)| *i <= 4 && p.extended())
                    .map(|(_, p)| p.start);
                let records = t
                    .chain
                    .iter()
                    .copied()
                    .chain(outer)
                    .filter(|at| *at < sectors);
                let mut runs: Vec<_> = records.map(|at| [at as u64, 1]).collect();
                runs.push([0, 1]);
                runs
            }
            None => vec![[0, 2], [last, 1]],
        };
        runs.into_iter().map(|run| bytes(f, sector, run)).collect()
    }

    fn remaining(&self, f: &mut File, sectors: usize, sector: usize) -> Result<Vec<Run>> {
        let mut runs = Vec::new();
        let mut parts: Vec<[usize; 2]> = Vec::new();
        let mut own = |t: &Table| parts.extend(t.parts().map(|(_, p)| [p.start, p.last()]));
        match self.table.as_ref().filter(|_| !self.is_whole()) {
            Some(t) if t.is_gpt() => {
                let low = t.low() as u64;
                runs.push([0, low]);
                runs.push([t.sectors as u64 + 1 - low, low - 1]);
                own(t);
            }
            Some(t) => {
                runs.push([0, 1]);
                if !t.is_dos() {
                    runs.push(t.run());
                }
                own(t);
            }
            None => {
                runs.push([0, START.min(sectors / 2) as u64]);
                let (_, start) = bytes(f, 1, [0, 512])?;
                if self.damage.is_some() && start.len() == 512 {
                    let entries = start[446..510]
                        .chunks_exact(16)
                        .filter(|e| !matches!(e[4], 0 | 0xee));
                    parts.extend(entries.filter_map(|e| {
                        let [from, size] = [8, 12].map(|at| crate::long(e, at));
                        Some([from, from + size.checked_sub(1)?])
                    }));
                }
            }
        }
        // A header without its table still leads a reader astray.
        for at in gpt::headers(f, sectors, sector)? {
            runs.push([at as u64, 1]);
        }
        let is_free = |at: u64| {
            at == 0
                || !parts
                    .iter()
                    .any(|[a, b]| (*a..=*b).contains(&(at as usize)))
        };
        let all = runs
            .into_iter()
            .flat_map(|[from, count]| from..from + count);
        let mut free: Vec<_> = all.filter(|at| is_free(*at)).collect();
        free.sort_unstable();
        free.dedup();
        let mut found: Vec<Run> = Vec::new();
        for at in free {
            match found.last_mut() {
                Some([from, count]) if *from + *count == at => *count += 1,
                _ => found.push([at, 1]),
            }
        }
        Ok(found)
    }
}

/// Whether the sectors that a table of any kind takes at both ends of the disk have only zeros.
fn is_empty(f: &mut File, sectors: usize, sector: usize) -> Result<bool> {
    let width = (gpt::width(128, sector) + 2).max(START).min(sectors / 2) as u64;
    for run in [[0, width], [sectors as u64 - width, width]] {
        if bytes(f, sector, run)?.1.iter().any(|b| *b != 0) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The kind of a table that is neither DOS nor GPT, by the bytes that mark it. All but those of
/// atari, which parted writes itself, are the numbers that the formats have for that.
fn other_kind(f: &mut File) -> Result<Option<&'static str>> {
    let (_, start) = bytes(f, 512, [0, 16])?;
    let has = |at: usize, bytes: &[u8]| start.get(at..at + bytes.len()) == Some(bytes);
    let amiga = (0..16).any(|n| has(n * 512, b"RDSK"));
    // The last one is "IBMA" in EBCDIC.
    let marks = [
        ("bsd", has(64, &[0x57, 0x45, 0x56, 0x82])),
        ("mac", has(0, b"ER") && has(512, b"PM")),
        ("amiga", amiga),
        ("sun", has(508, &[0xda, 0xbe])),
        ("dvh", has(0, &[0x0b, 0xe5, 0xa9, 0x41])),
        ("atari", has(455, b"PARTEDATARI")),
        ("pc98", has(4, b"IPL1") && has(510, &[85, 170])),
        ("aix", has(0, &[0xc9, 0xc2, 0xd4, 0xc1])),
    ];
    Ok(marks.iter().find(|mark| mark.1).map(|mark| mark.0))
}

impl Table {
    /// Whether a DOS table has the entry that stands for a GPT.
    fn is_protective(&self) -> bool {
        self.parts().any(|(_, p)| p.kind == "ee")
    }
    /// The partitions as the kernel has them: the number of each, with its first byte and its
    /// size.
    pub fn spans(&self) -> Vec<(u32, [u64; 2])> {
        let span = |(i, p): (usize, &Partition)| {
            // Of an extended partition, the kernel only has the first 1024 bytes, or one
            // larger sector.
            let size = match i <= 4 && self.is_outer(p) {
                true => p.size.min(1024_usize.div_ceil(self.sector)),
                false => p.size,
            };
            (i as u32, [p.start, size].map(|n| (n * self.sector) as u64))
        };
        // The files in the header of an SGI disk are no partitions for it.
        self.parts().filter(|(i, _)| self.scheme != Scheme::Sgi || *i <= 16).map(span).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::{image, put, slot};
    use crate::{long, quad, read, Uuid};

    const SECTORS: u64 = 4096;

    fn gpt(name: &str, sectors: u64, start: usize) -> File {
        let mut f = image(name, sectors, |_| ());
        let mut t = Table::new(sectors as usize, Scheme::Gpt, 512).unwrap();
        t.first = t.low();
        t.slots[0] = Some(Partition {
            start,
            size: 1000,
            kind: "0FC63DAF-8483-4772-8E79-3D69D8477DE4".into(),
            uuid: Uuid::parse(b"11111111-2222-3333-4444-555555555555").unwrap(),
            boot: false,
            name: "one".into(),
            attributes: 0,
            entry: None,
        });
        t.save(&mut f).unwrap();
        f
    }

    fn starts(f: &mut File) -> Vec<usize> {
        let reading = Reading::read(f, &Scheme::USUAL).unwrap();
        reading
            .table
            .iter()
            .flat_map(Table::parts)
            .map(|(_, p)| p.start)
            .collect()
    }

    /// The disk has grown, and a write that the power ended leaves the first copy half done.
    #[test]
    fn the_second_copy_is_found_where_the_first_header_names_it() {
        let mut f = gpt("reader-grown", SECTORS, 100);
        f.set_len(2 * SECTORS * 512).unwrap();
        put(&mut f, 2, 300, b"torn");
        assert_eq!(starts(&mut f), [100]);
        let reading = Reading::read(&mut f, &Scheme::USUAL).unwrap();
        let table = reading.table.as_ref().unwrap();
        assert_eq!((table.sectors as u64, table.displaced), (SECTORS, true));
        assert!(reading
            .warnings()
            .iter()
            .any(|w| w.contains("primary GPT table is corrupt")));
        // Without the second one either, both are.
        put(&mut f, SECTORS - 33, 300, b"torn");
        let reading = Reading::read(&mut f, &Scheme::USUAL).unwrap();
        assert!(reading.table.is_none() && !reading.is_blank());
        assert_eq!(reading.damage, Some(Damage::Corrupt));
    }

    #[test]
    fn copies_that_differ_and_odd_chains_are_told() {
        let mut f = gpt("reader-differs", SECTORS, 100);
        let mut other = gpt("reader-differs-other", SECTORS, 200);
        let second = read(&mut other, (SECTORS as usize - 33) * 512, 33 * 512).unwrap();
        put(&mut f, SECTORS - 33, 0, &second);
        let text = |f: &mut File| Reading::read(f, &Scheme::USUAL).unwrap().warnings().join("\n");
        assert!(text(&mut f).contains("not the same as the primary"));
        assert_eq!(starts(&mut f), [100]);

        let chain = |link: u32| {
            image("reader-chain", SECTORS, |f| {
                put(f, 0, 446, &slot(0, 5, 100, 3000));
                put(f, 0, 510, &[85, 170]);
                put(
                    f,
                    100,
                    446,
                    &[slot(0, 0x83, 10, 20), slot(0, 5, link, 100)].concat(),
                );
                put(f, 100, 510, &[85, 170]);
            })
        };
        assert!(text(&mut chain(0)).contains("linked in a circle"));
        assert!(text(&mut chain(90000)).contains("are damaged"));
    }

    /// A GPT whose entry in the MBR is gone, a boot indicator that is none, and bytes that say
    /// nothing are all something.
    #[test]
    fn whatever_is_there_is_not_blank() {
        let is_blank = |f: &mut File| Reading::read(f, &Scheme::USUAL).unwrap().is_blank();
        let mut f = gpt("reader-hidden", SECTORS, 100);
        put(&mut f, 0, 446, &[0; 64]);
        let reading = Reading::read(&mut f, &Scheme::USUAL).unwrap();
        assert!(matches!(reading.damage, Some(Damage::Because(_))) && !reading.is_blank());
        let mut f = image("reader-indicator", SECTORS, |f| {
            put(f, 0, 446, &slot(1, 0x83, 100, 1000));
            put(f, 0, 510, &[85, 170]);
        });
        assert!(!is_blank(&mut f));
        assert_eq!(starts(&mut f), [100]);
        assert!(is_blank(&mut image("reader-blank", SECTORS, |_| ())));
        for at in [5, SECTORS - 20] {
            assert!(!is_blank(&mut image("reader-noise", SECTORS, |f| put(
                f, at, 7, b"x"
            ))));
        }
        // What is far from both ends is not in the way of a table.
        assert!(is_blank(&mut image("reader-far", SECTORS, |f| put(
            f, 2000, 7, b"x"
        ))));
    }

    #[test]
    fn a_new_table_clears_only_what_is_the_old_one() {
        let remains = |f: &mut File| Reading::read(f, &Scheme::USUAL).unwrap().remains().to_vec();
        let mut f = gpt("reader-remains", SECTORS, 34);
        assert_eq!(remains(&mut f), [[0, 34], [SECTORS - 33, 33]]);
        f.set_len(2 * SECTORS * 512).unwrap();
        assert_eq!(remains(&mut f), [[0, 34], [SECTORS - 33, 33]]);
        // A partition up to the last sector, with what looks like a header in it.
        let mut f = image("reader-remains-dos", SECTORS, |f| {
            put(f, 0, 446, &slot(0, 0x83, 3, SECTORS as u32 - 3));
            put(f, 0, 510, &[85, 170]);
            put(f, 1, 0, b"EFI PART");
            put(f, SECTORS - 1, 0, b"EFI PART");
        });
        assert_eq!(remains(&mut f), [[0, 2]]);
        assert_eq!(
            remains(&mut image("reader-remains-none", SECTORS, |_| ())),
            [[0, 19]]
        );
    }

    #[test]
    fn a_change_shows_in_the_state() {
        let state = |f: &mut File| Reading::read(f, &Scheme::USUAL).unwrap().state().clone();
        let mut f = gpt("reader-state", SECTORS, 100);
        let old = state(&mut f);
        put(&mut f, 500, 0, b"data");
        assert!(state(&mut f) == old);
        put(&mut f, SECTORS - 2, 500, b"x");
        assert!(state(&mut f) != old);
        // The header names both ends of its table.
        assert_eq!(
            (quad(&old[0].1, 512 + 32), long(&old[0].1, 512 + 80)),
            (4095, 128)
        );
    }

    /// The marks in tables that parted 3.6 made.
    #[test]
    fn tables_of_other_kinds_have_their_names() {
        let with = |marks: &[(usize, &[u8])]| {
            let mut f = image("reader-kinds", 32, |f| {
                for (at, bytes) in marks {
                    put(f, *at as u64 / 512, *at % 512, bytes);
                }
            });
            let reading = Reading::read(&mut f, &[Scheme::Dos, Scheme::Gpt]).unwrap();
            (reading.other, reading.is_whole())
        };
        let end: (usize, &[u8]) = (510, &[85, 170]);
        let bsd: (usize, &[u8]) = (64, &[0x57, 0x45, 0x56, 0x82]);
        assert_eq!(with(&[]), (None, false));
        assert_eq!(with(&[end]), (None, false));
        assert_eq!(with(&[(0, b"GNU Parted Loopback 0")]), (None, true));
        assert_eq!(with(&[bsd]).0, Some("bsd"));
        assert_eq!(with(&[(0, b"ER"), (512, b"PM")]).0, Some("mac"));
        assert_eq!(with(&[(0, b"ER")]).0, None);
        assert_eq!(with(&[(1024, b"RDSK")]).0, Some("amiga"));
        assert_eq!(with(&[(16 * 512, b"RDSK")]).0, None);
        assert_eq!(with(&[(508, &[0xda, 0xbe])]).0, Some("sun"));
        assert_eq!(with(&[(0, &[0x0b, 0xe5, 0xa9, 0x41])]).0, Some("dvh"));
        assert_eq!(with(&[(455, b"PARTEDATARI")]).0, Some("atari"));
        assert_eq!(with(&[(4, b"IPL1"), end]).0, Some("pc98"));
    }
}
