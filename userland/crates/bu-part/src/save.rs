//! The one place that writes a table, of any kind and for every program. Between any two of its
//! writes, the disk holds a table that can be read whole: the old one or the new one. So the
//! parts that no reader of the old table looks at come first. Then one write leads from the old
//! table to the new one, and only then goes what is left of the old one. Each step is on the
//! disk before the next one begins.
//!
//! Two sectors cannot change in one write. Where an old and a new DOS table have an extended
//! partition that starts in the same sector, the disk has for a moment the primary partitions
//! of one of them and the logical ones of the other.
use super::{dos, foreign, gpt, read, write, Scheme, Table};
use std::{
    fs::File,
    io::{Error, Result},
};

/// What changes on the disk together with the table.
#[derive(Default)]
pub struct Besides {
    /// The code to start from, or zeros in its place. A table that has these bytes itself keeps
    /// its own.
    pub start: Option<Vec<u8>>,
    /// Marks to clear once the table is there: the byte where each one is, and what is there. A
    /// place that has something else stays as it is.
    pub marks: Vec<(u64, Vec<u8>)>,
    /// Bytes to clear then, whatever they are: the first one, and how many. What the table has
    /// there itself stays.
    pub clear: Vec<[u64; 2]>,
}

/// Bytes, and the byte of the disk where they go.
pub(crate) type Piece = (usize, Vec<u8>);
/// What is written before a sync. It can go in any order.
pub(crate) type Step = Vec<Piece>;

/// Where the identifier of a DOS table is, and so the end of what a machine starts from.
const ROOM: usize = 440;

/// The table that is on the disk now, as far as someone has to read it until the new one is
/// there.
#[derive(Default)]
pub(crate) struct Old {
    /// The sectors that it is read from: the first one, and the end. The boot records of logical
    /// partitions are not among them.
    runs: Vec<[usize; 2]>,
    /// The boot records of its logical partitions.
    pub(crate) chain: Vec<usize>,
    /// The table, if it is a DOS table.
    pub(crate) dos: Option<Table>,
}

impl Old {
    fn read(f: &mut File, t: &Table) -> Result<Self> {
        let mut old = Self::default();
        if t.own.slice.is_some() {
            return Ok(old);
        }
        let own = [t.scheme];
        // Not everybody knows every kind, and a disk can have the marks of two.
        let known: &[&[Scheme]] = match t.loaded {
            true => &[&own],
            false => &[&Scheme::ALL, &Scheme::USUAL, &[]],
        };
        for kinds in known {
            match Table::load_of(f, t.sector, kinds) {
                Ok(Some(found)) if found.is_gpt() => old.keep_gpt(f, t)?,
                Ok(Some(found)) if found.hidden.is_some() => {}
                Ok(Some(found)) if found.is_dos() => {
                    old.runs.push([0, 1]);
                    old.chain.extend(&found.chain);
                    old.dos = Some(found);
                }
                Ok(Some(found)) => {
                    old.runs.extend(found.needed());
                    old.chain.extend(&found.chain);
                }
                Ok(None) => {}
                Err(e) if e.raw_os_error().is_some() => return Err(e),
                // The kernel reads a GPT that is refused here, such as one behind a hybrid MBR.
                Err(_) => old.keep_gpt(f, t)?,
            }
        }
        Ok(old)
    }

    /// One whole copy of a GPT is enough: the first one, unless it is damaged.
    fn keep_gpt(&mut self, f: &mut File, t: &Table) -> Result<()> {
        let Some((at, width)) = gpt::good(f, bu_probe::size(f)? as usize / t.sector, t.sector)? else {
            return Ok(());
        };
        self.runs.push([0, 1]);
        self.runs.push(if at == 1 { [1, 2 + width] } else { [at - width, at + 1] });
        Ok(())
    }

    /// Whether the old table is read from this sector, but for boot records of logical
    /// partitions.
    pub(crate) fn has(&self, at: usize) -> bool {
        self.runs.iter().any(|run| (run[0]..run[1]).contains(&at))
    }

    /// Whether it is read from any of the sectors that these bytes go to.
    fn needs(&self, (at, bytes): &Piece, sector: usize) -> bool {
        let [from, to] = [at / sector, (at + bytes.len()).div_ceil(sector)];
        let runs = self.runs.iter().any(|run| run[0] < to && from < run[1]);
        runs || self.chain.iter().any(|at| (from..to).contains(at))
    }
}

/// The error for a sector that both tables need.
pub(crate) fn in_the_way(at: usize) -> Error {
    Error::other(format!(
        "the new table needs sector {at}, which the old one is read from: write a table without partitions first"
    ))
}

/// One write of whole sectors that puts these pieces on the disk, with what is there between
/// them. Sectors at either end that have their bytes already are left out.
fn join(f: &mut File, sector: usize, pieces: &[Piece]) -> Result<Option<Piece>> {
    let from = pieces.iter().map(|p| p.0 / sector).min();
    let to = pieces.iter().map(|p| (p.0 + p.1.len()).div_ceil(sector)).max();
    let (Some(from), Some(to)) = (from, to) else {
        return Ok(None);
    };
    let had = read(f, from * sector, (to - from) * sector)?;
    let mut new = had.clone();
    for (at, bytes) in pieces {
        new[at - from * sector..][..bytes.len()].copy_from_slice(bytes);
    }
    let differs = |i: &usize| new[i * sector..][..sector] != had[i * sector..][..sector];
    let (Some(first), Some(last)) = ((0..to - from).find(differs), (0..to - from).rfind(differs)) else {
        return Ok(None);
    };
    Ok(Some(((from + first) * sector, new[first * sector..(last + 1) * sector].to_vec())))
}

/// A step with whole sectors for each of its pieces.
fn each(f: &mut File, sector: usize, step: Step) -> Result<Step> {
    let mut whole = Step::new();
    for piece in step {
        whole.extend(join(f, sector, &[piece])?);
    }
    Ok(whole)
}

/// Write the steps, each of them down to the disk before the next.
fn run(f: &mut File, steps: &[Step]) -> Result<()> {
    for step in steps {
        for (at, bytes) in step {
            write(f, *at, bytes)?;
        }
        f.sync_all()?;
    }
    Ok(())
}

/// The bytes of the old tables that would still show one of them, outside of what a new table
/// has written.
fn marks(f: &mut File, sector: usize, spare: bool) -> Result<Vec<[usize; 2]>> {
    let sectors = bu_probe::size(f)? as usize / sector;
    let mut found = foreign::marks(f, sector, sectors)?;
    if !spare {
        for at in [sectors - 1, 1] {
            if read(f, at * sector, 8)? == b"EFI PART" {
                found.push([at * sector, 8]);
            }
        }
    }
    Ok(found)
}

/// The step that clears these bytes, but for those that the new table has, given by their
/// first and their end.
fn clearing(f: &mut File, clear: Vec<[usize; 2]>, besides: &Besides, own: &mut [[usize; 2]]) -> Result<Step> {
    let mut all = clear;
    all.extend(besides.clear.iter().map(|run| run.map(|n| n as usize)));
    for (at, bytes) in &besides.marks {
        if read(f, *at as usize, bytes.len())? == *bytes {
            all.push([*at as usize, bytes.len()]);
        }
    }
    own.sort_unstable();
    let mut step = Step::new();
    for [mut at, length] in all {
        let end = at + length;
        for &[from, to] in own.iter().chain(&[[end, end]]) {
            let stop = from.clamp(at, end);
            if stop > at && read(f, at, stop - at)?.iter().any(|b| *b != 0) {
                step.push((at, vec![0; stop - at]));
            }
            at = at.max(to).min(end);
        }
    }
    Ok(step)
}

impl Table {
    pub fn save(&self, f: &mut File) -> Result<()> {
        self.save_with(f, &Besides::default())
    }

    /// Write the table, and change these bytes with it. Nothing is written when an error comes
    /// from the table, and not from the disk.
    pub fn save_with(&self, f: &mut File, besides: &Besides) -> Result<()> {
        let steps = self.steps(f, besides)?;
        run(f, &steps)?;
        f.sync_all()
    }

    /// Everything that is to be written, in its order.
    pub(crate) fn steps(&self, f: &mut File, besides: &Besides) -> Result<Vec<Step>> {
        self.check(f)?;
        let size = self.sector;
        let old = Old::read(f, self)?;
        // What comes before the one write that counts, the pieces of that, and what follows.
        let (mut early, mut head, mut late) = (Vec::new(), Step::new(), Vec::new());
        match self.scheme {
            Scheme::Gpt => {
                let [mbr, first, second] = gpt::images(f, self)?;
                match old.needs(&second, size) {
                    true => late.push(vec![second]),
                    false => early.push(vec![second]),
                }
                match old.needs(&first, size) {
                    true => head.push(first),
                    false => early.push(vec![first]),
                }
                head.push(mbr);
            }
            Scheme::Dos => {
                [early, late] = dos::plan(f, self, &old)?;
                head.push((ROOM, dos::image(f, self)?));
            }
            _ => {
                early = self.records(f, &old)?;
                head.push((self.place().0, self.body()?));
                // Entries of a DOS table would hide the label behind them.
                if !self.loaded && self.place().0 == size && self.own.slice.is_none() {
                    head.push((ROOM, vec![0; 512 - ROOM]));
                }
            }
        }
        let is_whole = self.own.slice.is_none();
        let is_new = !self.loaded && is_whole;
        // The old table has its marks where others have something to start from.
        let start = match &besides.start {
            None if is_new && foreign::is_in_start(f, size)? => Some(vec![0; ROOM]),
            start => start.clone(),
        };
        if head.iter().all(|piece| piece.0 > 0) && is_whole {
            head.extend(start.map(|start| (0, start)));
        }
        let every = early.iter().chain(&late).flatten().chain(&head);
        let mut own: Vec<_> = every.map(|(at, bytes)| [*at, at + bytes.len()]).collect();
        let gone = if is_new { marks(f, size, self.spare)? } else { Vec::new() };
        let gone = clearing(f, gone, besides, &mut own)?;
        let mut steps = Vec::new();
        for step in early {
            steps.push(each(f, size, step)?);
        }
        steps.push(join(f, size, &head)?.into_iter().collect());
        for step in late {
            steps.push(each(f, size, step)?);
        }
        steps.push(gone);
        steps.retain(|step| !step.is_empty());
        Ok(steps)
    }
}

/// Have a disk without a table, whose first sector has this text instead.
pub fn no_table(f: &mut File, sector: usize, text: &[u8], besides: &Besides) -> Result<()> {
    let steps = without(f, sector, text, besides)?;
    run(f, &steps)
}

fn without(f: &mut File, sector: usize, text: &[u8], besides: &Besides) -> Result<Vec<Step>> {
    let mut first = text.to_vec();
    first.resize(sector, 0);
    let gone = marks(f, sector, false)?;
    let gone = clearing(f, gone, besides, &mut [[0, sector]])?;
    let first = join(f, sector, &[(0, first)])?.into_iter().collect();
    Ok(vec![first, gone])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{list::tests::image, random, Partition, Uuid};

    const SECTORS: usize = 409600;
    const CYLINDER: usize = 16065;

    /// What a reader has of a table: the kind, the identifier, and the partitions.
    type Seen = Option<(Scheme, String, Vec<Row>)>;
    type Row = (usize, usize, usize, String, String, usize, Uuid);

    fn rows(t: &Table) -> Vec<Row> {
        let row = |(i, p): (usize, &Partition)| (i, p.start, p.size, p.kind.clone(), p.name.clone(), p.attributes, p.uuid);
        t.parts().map(row).collect()
    }

    /// What each kind of reader has: those that know every kind, those of fdisk, those that know
    /// only the tables of a PC, and those that know one more.
    fn see(f: &mut File) -> Vec<Seen> {
        let mut known: Vec<Vec<Scheme>> = vec![Scheme::ALL.to_vec(), Scheme::USUAL.to_vec(), Vec::new()];
        known.extend(Scheme::ALL[2..].iter().map(|kind| vec![*kind]));
        let mut all = Vec::new();
        for kinds in known {
            let found = Table::load_of(f, 512, &kinds);
            all.push(found.unwrap_or(None).map(|t| (t.scheme, t.id.clone(), rows(&t))));
        }
        all
    }

    fn part(t: &Table, start: usize, size: usize) -> Partition {
        let kind = match t.scheme {
            Scheme::Gpt => t.usual_kind(0),
            Scheme::Mac => "Apple_HFS",
            Scheme::Amiga => "4c4e5800",
            Scheme::Atari => "GEM",
            Scheme::Pc98 => "2062",
            Scheme::Dos => "83",
            _ => "7",
        };
        Partition {
            start,
            size,
            kind: kind.into(),
            boot: false,
            uuid: if t.is_gpt() { random().unwrap() } else { Uuid([0; 16]) },
            name: if matches!(t.scheme, Scheme::Mac | Scheme::Amiga) { "one".into() } else { String::new() },
            attributes: 0,
            entry: None,
        }
    }

    /// A new table with two partitions, the first of which starts N cylinders on.
    fn table(kind: Scheme, n: usize) -> Table {
        let mut t = Table::new(SECTORS, kind, 512).unwrap();
        let free = if kind == Scheme::Mac { 1 } else { 0 };
        t.slots[free] = Some(part(&t, n * CYLINDER, CYLINDER));
        t.slots[free + 1] = Some(part(&t, (n + 2) * CYLINDER, 3 * CYLINDER));
        t
    }

    /// One with logical partitions in an extended one.
    fn logical(base: usize, starts: &[usize], size: usize) -> Table {
        let mut t = Table::new(SECTORS, Scheme::Dos, 512).unwrap();
        t.slots[0] = Some(part(&t, 1024, 512));
        let last = starts.last().unwrap() + size;
        t.slots[1] = Some(Partition { kind: "5".into(), ..part(&t, base, last - base) });
        for start in starts {
            t.add_logical(part(&t, *start, size)).unwrap();
        }
        t
    }

    fn atari(n: usize) -> Table {
        let mut t = Table::new(SECTORS, Scheme::Atari, 512).unwrap();
        t.set_xgm(Some(Partition { kind: "XGM".into(), ..part(&t, 100_000 + 7 * n, 90_000) }));
        for (i, at) in [101_000 + n, 120_000 + n].into_iter().enumerate() {
            t.slots[i] = Some(Partition { attributes: foreign::LOGICAL, ..part(&t, at, 1000) });
        }
        t
    }

    fn whole(steps: &[Step]) -> usize {
        steps.iter().map(Vec::len).sum()
    }

    /// Stop after each write that can have been done, and judge what each reader has then.
    fn stop_everywhere(f: &mut File, steps: &[Step], judge: impl Fn(&[Seen], &[Seen], &[Seen], &str)) -> Vec<Seen> {
        let old = see(f);
        let undo: Vec<Step> = steps
            .iter()
            .map(|step| step.iter().map(|(at, bytes)| (*at, read(f, *at, bytes.len()).unwrap())).collect())
            .collect();
        run(f, steps).unwrap();
        let new = see(f);
        for step in undo.iter().rev() {
            step.iter().for_each(|(at, bytes)| write(f, *at, bytes).unwrap());
        }
        for (n, step) in steps.iter().enumerate() {
            let sets: Vec<usize> = match step.len() {
                0..=5 => (0..1 << step.len()).collect(),
                // Each alone, and all up to it.
                many => (0..many.min(60)).flat_map(|i| [1 << i, (2 << i) - 1]).collect(),
            };
            for set in sets {
                let chosen = || step.iter().zip(&undo[n]).enumerate().filter(move |(i, _)| set >> i & 1 == 1);
                chosen().for_each(|(_, (piece, _))| write(f, piece.0, &piece.1).unwrap());
                judge(&old, &new, &see(f), &format!("step {n} of {}, writes {set:b}", steps.len()));
                chosen().for_each(|(_, (_, had))| write(f, had.0, &had.1).unwrap());
            }
            run(f, std::slice::from_ref(step)).unwrap();
        }
        assert!(see(f) == new);
        new
    }

    fn one_of_both(old: &[Seen], new: &[Seen], now: &[Seen], at: &str) {
        for (i, now) in now.iter().enumerate() {
            assert!(*now == old[i] || *now == new[i], "{at}, reader {i}: {now:?} is neither {:?} nor {:?}", old[i], new[i]);
        }
    }

    type Make = Box<dyn Fn() -> Table>;

    /// Tables of every kind, with a word for each.
    fn all(n: usize) -> Vec<(String, Make)> {
        let mut found: Vec<(String, Make)> = Vec::new();
        for kind in Scheme::ALL {
            found.push((kind.name().into(), Box::new(move || table(kind, n))));
            found.push((format!("empty {}", kind.name()), Box::new(move || Table::new(SECTORS, kind, 512).unwrap())));
        }
        let first = move || {
            let mut t = Table::new(SECTORS, Scheme::Bsd, 512).unwrap();
            t.put_in_first_sector();
            t.slots[0] = Some(part(&t, n * CYLINDER, CYLINDER));
            t
        };
        found.push(("bsd in the first sector".into(), Box::new(first)));
        found.push(("logical".into(), Box::new(move || logical(4096 * n, &[4096 * n + 100, 4096 * n + 9000, 4096 * n + 20000], 2048))));
        found.push(("atari with logical ones".into(), Box::new(move || atari(n))));
        found
    }

    /// Every kind of table over every other, and over a GPT with a damaged copy.
    #[test]
    fn at_every_moment_there_is_the_old_table_or_the_new_one() {
        let mut f = image("save-pairs", SECTORS as u64, |_| ());
        for (old_name, old) in all(1) {
            for damaged in [None, Some(1), Some(SECTORS - 1)] {
                if damaged.is_some() && old_name != "gpt" {
                    continue;
                }
                for (new_name, new) in all(3) {
                    f.set_len(0).unwrap();
                    f.set_len(SECTORS as u64 * 512).unwrap();
                    old().save(&mut f).unwrap();
                    if let Some(at) = damaged {
                        write(&mut f, at * 512 + 60, b"damage").unwrap();
                    }
                    let new = new();
                    let steps = match new.steps(&mut f, &Besides::default()) {
                        Ok(steps) => steps,
                        Err(e) => panic!("{old_name} and {new_name}: {e}"),
                    };
                    let shown = |old: &[Seen], new: &[Seen], now: &[Seen], at: &str| {
                        one_of_both(old, new, now, &format!("{new_name} over {old_name}, {damaged:?}, {at}"));
                    };
                    let done = stop_everywhere(&mut f, &steps, shown);
                    // Whoever knows the kind has the new table in the end, and nobody the old one.
                    let is_known = |i: usize| i == 0 || new.is_dos() || new.is_gpt();
                    for (i, now) in done.iter().enumerate().filter(|(i, _)| is_known(*i)) {
                        assert_eq!(now.as_ref().map(|now| &now.2), Some(&rows(&new)), "{new_name} over {old_name}, reader {i}");
                    }
                    // That of a PC-98 ends as a DOS table without partitions does.
                    let left = done.iter().flatten().filter(|now| now.0 != new.scheme && !now.2.is_empty());
                    assert_eq!(left.count(), 0, "{new_name} over {old_name}");
                }
            }
        }
    }

    /// The boot records of an old and a new DOS table in each other's way.
    #[test]
    fn logical_partitions_make_way_for_others() {
        let mut f = image("save-logical", SECTORS as u64, |_| ());
        let base = 40960;
        let tables: Vec<(&str, Table)> = vec![
            ("some", logical(base, &[base + 2048, base + 12288, base + 32768], 2048)),
            ("in the second", logical(base + 10240, &[base + 12288, base + 32768], 4096)),
            ("before", logical(base - 20480, &[base - 18432, base + 2048, base + 22528], 2048)),
            ("smaller", logical(base, &[base + 2048, base + 12288], 1024)),
        ];
        for (a, old) in &tables {
            for (b, new) in tables.iter().filter(|(b, _)| a != b) {
                f.set_len(0).unwrap();
                f.set_len(SECTORS as u64 * 512).unwrap();
                old.save(&mut f).unwrap();
                let same = old.records[0] == new.records[0];
                let steps = new.steps(&mut f, &Besides::default()).unwrap();
                stop_everywhere(&mut f, &steps, |old, new, now, at| {
                    let at = format!("{b} over {a}, {at}");
                    if !same {
                        return one_of_both(old, new, now, &at);
                    }
                    // With both at one start, the table is whole, and each partition is one of them.
                    let rows = |seen: &Seen| seen.as_ref().map(|seen| seen.2.clone()).unwrap_or_default();
                    for row in rows(&now[0]) {
                        assert!(rows(&old[0]).contains(&row) || rows(&new[0]).contains(&row), "{at}: {row:?}");
                    }
                });
                assert!(Table::load(&mut f).unwrap().unwrap().changeable().is_ok());
            }
        }
    }

    /// Changes of a table that is there, and none at all.
    #[test]
    fn a_table_that_does_not_change_is_not_written() {
        let mut f = image("save-same", SECTORS as u64, |_| ());
        for (name, make) in all(1) {
            f.set_len(0).unwrap();
            f.set_len(SECTORS as u64 * 512).unwrap();
            make().save(&mut f).unwrap();
            let mut t = Table::load_of(&mut f, 512, &Scheme::ALL).unwrap().unwrap();
            assert_eq!(whole(&t.steps(&mut f, &Besides::default()).unwrap()), 0, "{name}");
            let Some(i) = t.parts().map(|(i, _)| i - 1).last().filter(|_| t.scheme != Scheme::Mac) else {
                continue;
            };
            t.remove(i);
            let steps = t.steps(&mut f, &Besides::default()).unwrap();
            assert!(whole(&steps) > 0, "{name}");
            stop_everywhere(&mut f, &steps, |old, new, now, at| one_of_both(old, new, now, &format!("{name}, {at}")));
        }
    }

    /// Bytes in the sectors of a table that no part of it has stay, whatever changes.
    #[test]
    fn what_a_table_does_not_know_stays() {
        let mut f = image("save-unknown", SECTORS as u64, |_| ());
        // The free entries of each kind, and what is besides them, by their places on the disk.
        let places: [(Scheme, &[usize]); 9] = [
            (Scheme::Dos, &[444, 100, 480 + 5]),
            (Scheme::Gpt, &[440, 444, 512 + 200, 1024 + 128 * 5 + 40]),
            (Scheme::Sun, &[200, 142 + 4 * 6, 146 + 4 * 6 - 1]),
            (Scheme::Sgi, &[312 + 12 * 5 + 7, 312 + 12 * 6 + 11]),
            // Entry 7 is behind those that the label counts.
            (Scheme::Bsd, &[512 + 148 + 16 * 3 - 2, 512 + 148 + 16 * 7, 512 + 500]),
            (Scheme::Mac, &[20, 1024 + 200, 512 * 20]),
            (Scheme::Amiga, &[10, 700]),
            (Scheme::Atari, &[10, 454 + 12 * 3 + 9, 600]),
            (Scheme::Pc98, &[40, 512 + 32 * 5 + 9, 512 + 480 + 20]),
        ];
        for (kind, places) in places {
            f.set_len(0).unwrap();
            f.set_len(SECTORS as u64 * 512).unwrap();
            table(kind, 1).save(&mut f).unwrap();
            for at in places {
                write(&mut f, *at, &[0x21]).unwrap();
            }
            mend(&mut f, kind);
            let before = read(&mut f, 0, 64 * 512).unwrap();
            let mut t = Table::load_of(&mut f, 512, &[kind]).unwrap().unwrap();
            assert!(t.changeable().is_ok(), "{kind:?}");
            assert_eq!(whole(&t.steps(&mut f, &Besides::default()).unwrap()), 0, "{kind:?}");
            let last = t.parts().last().unwrap().0 - 1;
            t.slots[last].as_mut().unwrap().size = 2 * CYLINDER;
            t.save(&mut f).unwrap();
            let after = read(&mut f, 0, 64 * 512).unwrap();
            for at in places {
                assert_eq!((before[*at], after[*at]), (0x21, 0x21), "{kind:?} at {at}");
            }
        }
        // A partition whose entry would go over code is refused.
        f.set_len(0).unwrap();
        f.set_len(SECTORS as u64 * 512).unwrap();
        table(Scheme::Bsd, 1).save(&mut f).unwrap();
        write(&mut f, 512 + 148 + 16 * 7 + 3, &[0xeb]).unwrap();
        let mut t = Table::load(&mut f).unwrap().unwrap();
        t.slots[7] = Some(part(&t, 8 * CYLINDER, 100));
        assert!(t.save(&mut f).unwrap_err().to_string().contains("partition h"));
        t.slots[7] = None;
        t.slots[4] = Some(part(&t, 8 * CYLINDER, 100));
        t.save(&mut f).unwrap();
        assert_eq!(read(&mut f, 512 + 148 + 16 * 7 + 3, 1).unwrap(), [0xeb]);
    }

    /// Make the checksums right again, as a program of that system would have them.
    fn mend(f: &mut File, kind: Scheme) {
        let mut m = read(f, 0, 512).unwrap();
        let be = |b: &[u8]| usize::from(b[0]) << 8 | usize::from(b[1]);
        match kind {
            Scheme::Sun => {
                m[510..].fill(0);
                let sum = m.chunks_exact(2).fold(0, |all, b| all ^ be(b)) as u16;
                m[510..].copy_from_slice(&sum.to_be_bytes());
            }
            Scheme::Sgi => {
                m[504..508].fill(0);
                let sum = m.chunks_exact(4).fold(0_u32, |all, b| all.wrapping_add(u32::from_be_bytes(b.try_into().unwrap())));
                m[504..508].copy_from_slice(&sum.wrapping_neg().to_be_bytes());
            }
            Scheme::Bsd => {
                let mut b = read(f, 512, 512).unwrap();
                let count = usize::from(b[138]);
                b[136..138].fill(0);
                let sum = b[..148 + 16 * count].chunks_exact(2).fold(0, |all, b| all ^ be(b)) as u16;
                b[136..138].copy_from_slice(&sum.to_be_bytes());
                write(f, 512, &b).unwrap();
            }
            Scheme::Atari => {
                m[510..].fill(0);
                let sum = m.chunks_exact(2).fold(0, |all, b| all + be(b)) & 0xffff;
                m[510..].copy_from_slice(&((0x14321 - sum) as u16).to_be_bytes());
            }
            Scheme::Gpt => {
                for (header, entries) in [(1, 2), (SECTORS - 1, SECTORS - 33)] {
                    let a = read(f, 1024, 128 * 128).unwrap();
                    write(f, entries * 512, &a).unwrap();
                    let mut h = read(f, header * 512, 512).unwrap();
                    h[200] = 0x21;
                    crate::put32(&mut h, 88, crate::crc32(0, &a) as usize);
                    crate::put32(&mut h, 16, 0);
                    let check = crate::crc32(0, &h[..92]) as usize;
                    crate::put32(&mut h, 16, check);
                    write(f, header * 512, &h).unwrap();
                }
            }
            _ => {}
        }
        if matches!(kind, Scheme::Sun | Scheme::Sgi | Scheme::Atari) {
            write(f, 0, &m).unwrap();
        }
    }

    /// What goes with a table: it stays until the table is there, and never costs the table a byte.
    #[test]
    fn marks_go_after_the_table_is_there() {
        let mut f = image("save-marks", SECTORS as u64, |_| ());
        write(&mut f, 0, &[7; 512]).unwrap();
        write(&mut f, 510, &[85, 170]).unwrap();
        write(&mut f, 9000, b"mark").unwrap();
        write(&mut f, 9100, b"other").unwrap();
        let besides = Besides {
            start: Some(vec![0; ROOM]),
            marks: vec![(510, vec![85, 170]), (9000, b"mark".to_vec()), (9100, b"mark".to_vec())],
            clear: vec![[0, 1024]],
        };
        let t = table(Scheme::Dos, 1);
        let steps = t.steps(&mut f, &besides).unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].iter().map(|piece| piece.0).collect::<Vec<_>>(), [0]);
        run(&mut f, &steps).unwrap();
        assert_eq!(rows(&Table::load(&mut f).unwrap().unwrap()), rows(&t));
        assert_eq!(read(&mut f, 0, ROOM).unwrap(), [0; ROOM]);
        assert_eq!(read(&mut f, 9000, 4).unwrap(), [0; 4]);
        assert_eq!(read(&mut f, 9100, 5).unwrap(), b"other");
        // A disk that is to have no table keeps the old one until its text is there.
        for (name, make) in all(1) {
            make().save(&mut f).unwrap();
            let clear = [[0, 64 * 512]].to_vec();
            let steps = without(&mut f, 512, b"nothing", &Besides { clear, ..Besides::default() }).unwrap();
            let new = stop_everywhere(&mut f, &steps, |old, new, now, at| one_of_both(old, new, now, &format!("none over {name}, {at}")));
            assert!(new.iter().all(Option::is_none), "{name}");
        }
    }
}
