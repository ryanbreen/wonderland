//! The archive of many locales in one file. A header gives the place of a
//! hash table of names, the names, a table of locales, and a hash table of
//! checksums; the compiled categories follow.
use crate::format::{order, string, CATEGORIES};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::iter;
use std::path::Path;

pub const NAME: &str = "locale-archive";

const MAGIC: u32 = 0xde02_0109;
/// The words of the header.
const HEADER: usize = 14;
/// The parts of a locale: the categories, and one that holds all of the
/// small categories together.
const PARTS: usize = 13;
/// The place of each category among the parts, in the order of CATEGORIES.
const PART: [usize; 12] = [0, 1, 2, 3, 4, 5, 7, 8, 9, 10, 11, 12];
const ALL: usize = 6;
/// The bytes of a locale in its table: a count, and the places of the parts.
const RECORD: usize = 4 + 8 * PARTS;
/// The sizes of the tables in a new archive: names, bytes of names, locales,
/// and checksums.
const SIZES: [u32; 4] = [907, 7500, 420, 2003];
/// The tables of an archive with every locale there is are far smaller.
const MAX_TABLES: u32 = 256 * 1024 * 1024;

/// The hash of the names, and of the checksums.
fn hash(bytes: &[u8]) -> u32 {
    let hash = bytes.iter().fold(bytes.len() as u32, |hash, &b| {
        hash.rotate_left(9).wrapping_add(u32::from(b))
    });
    if hash == 0 {
        u32::MAX
    } else {
        hash
    }
}

/// Where a file is in the archive: its offset and size.
pub type Place = (u32, u32);

/// One locale.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    parts: [Place; PARTS],
}

impl Entry {
    fn new(record: &[u8], big: bool, size: u64) -> Option<Self> {
        let mut words = record.as_chunks::<4>().0.iter().map(|&b| order(b, big));
        words.next()?;
        let mut parts = [(0, 0); PARTS];
        for part in &mut parts {
            *part = (words.next()?, words.next()?);
            if u64::from(part.0) + u64::from(part.1) > size {
                return None;
            }
        }
        Some(Self { parts })
    }
    /// The place of a category by its number in CATEGORIES.
    pub fn place(&self, category: usize) -> Place {
        self.parts[PART[category]]
    }
    /// The places of all parts, which tell one locale from another.
    pub fn places(&self) -> [Place; PARTS] {
        self.parts
    }
    /// The part that holds a category with others.
    pub fn shared(&self, category: usize) -> Option<Place> {
        let (at, size) = self.place(category);
        let (from, all) = self.parts[ALL];
        let end = |at, size| u64::from(at) + u64::from(size);
        (all != 0 && at >= from && end(at, size) <= end(from, all)).then_some((from, all))
    }
}

fn read_at(mut file: &File, at: u64, data: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(data)
}

/// The words of the header, if this is an archive.
fn header(file: &File, big: bool) -> io::Result<[u32; HEADER]> {
    let mut bytes = [0; 4 * HEADER];
    read_at(file, 0, &mut bytes)?;
    let mut head = [0; HEADER];
    for (word, &bytes) in head.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *word = order(bytes, big);
    }
    if head[0] != MAGIC {
        return Err(invalid("bad magic value in archive header"));
    }
    Ok(head)
}

/// Find one locale by the hash of its name, without reading the tables.
pub fn lookup(file: &File, name: &[u8]) -> io::Result<Option<Entry>> {
    let big = cfg!(target_endian = "big");
    let [_, _, names, _, slots, _, _, _, records, _, record_slots, ..] = header(file, big)?;
    if slots <= 2 {
        return Err(invalid("archive header is damaged"));
    }
    let wanted = hash(name);
    // A damaged table without a free slot must not keep the search going.
    for slot in probe(wanted, slots).take(slots as usize) {
        let mut words = [0; 12];
        read_at(file, u64::from(names) + 12 * u64::from(slot), &mut words)?;
        let words = words.as_chunks::<4>().0;
        let [hash, text, place] = [0, 1, 2].map(|n| order(words[n], big));
        if text == 0 {
            return Ok(None);
        }
        if hash != wanted {
            continue;
        }
        let mut found = vec![0; name.len() + 1];
        read_at(file, text.into(), &mut found)?;
        if found.strip_suffix(b"\0") != Some(name) {
            continue;
        }
        let end = u64::from(records) + u64::from(record_slots) * RECORD as u64;
        if place < records || u64::from(place) >= end {
            break;
        }
        let mut record = [0; RECORD];
        read_at(file, place.into(), &mut record)?;
        let entry = Entry::new(&record, big, file.metadata()?.len());
        return entry
            .map(Some)
            .ok_or_else(|| invalid("archive header is damaged"));
    }
    Ok(None)
}

/// A part of the archive.
pub fn part(file: &File, (at, size): Place) -> io::Result<Vec<u8>> {
    if u64::from(at) + u64::from(size) > file.metadata()?.len() {
        return Err(invalid("archive is damaged"));
    }
    let mut data = vec![0; size as usize];
    read_at(file, at.into(), &mut data)?;
    Ok(data)
}

/// An archive that is being read.
pub struct Archive {
    file: File,
    pub locales: BTreeMap<Vec<u8>, Entry>,
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

impl Archive {
    /// The archive of this machine's C library.
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::read(File::open(path)?, cfg!(target_endian = "big"))
    }

    /// Read an archive whose tables have this order of bytes.
    pub fn read(mut file: File, big: bool) -> io::Result<Self> {
        let short = |e: io::Error| match e.kind() {
            io::ErrorKind::InvalidData => e,
            _ => invalid("cannot read archive header"),
        };
        let [_, _, names, _, name_slots, _, _, _, records, _, record_slots, sums, _, _] =
            header(&file, big).map_err(short)?;
        if sums > MAX_TABLES {
            return Err(invalid("archive tables are too large"));
        }
        let mut tables = vec![0; sums as usize];
        file.rewind()?;
        file.read_exact(&mut tables).map_err(short)?;
        let size = file.metadata()?.len();
        let record = |at: u32| -> Option<Entry> {
            let end = u64::from(records) + u64::from(record_slots) * RECORD as u64;
            if at < records || u64::from(at) >= end {
                return None;
            }
            Entry::new(tables.get(at as usize..)?.get(..RECORD)?, big, size)
        };
        let mut locales = BTreeMap::new();
        for slot in 0..u64::from(name_slots) {
            let at = usize::try_from(u64::from(names) + 12 * slot).unwrap_or(usize::MAX);
            let words = tables.get(at..).and_then(|t| t.first_chunk::<12>());
            let words = words.ok_or_else(|| invalid("archive header is damaged"))?;
            let words = words.as_chunks::<4>().0;
            let (name, place) = (order(words[1], big), order(words[2], big));
            if name == 0 || place == 0 {
                continue;
            }
            let name = tables.get(name as usize..).map(string);
            let (Some(name), Some(entry)) = (name, record(place)) else {
                return Err(invalid("archive header is damaged"));
            };
            locales.insert(name.to_vec(), entry);
        }
        Ok(Self { file, locales })
    }

    /// How many names have a part.
    pub fn names(&self, place: Place) -> usize {
        self.locales
            .values()
            .filter(|entry| entry.parts.contains(&place))
            .count()
    }

    pub fn data(&self, place: Place) -> io::Result<Vec<u8>> {
        part(&self.file, place)
    }
}

/// The compiled categories of a locale, in the order of CATEGORIES.
pub type Categories = [Vec<u8>; 12];

/// Whether a category is stored with the other small ones. These two are
/// large, and the same in many locales.
fn is_small(category: usize) -> bool {
    !matches!(CATEGORIES[category].name, "LC_CTYPE" | "LC_COLLATE")
}

type Checksum = fn(&[u8]) -> [u8; 16];

/// An archive that is being written.
pub struct Builder {
    big: bool,
    checksum: Checksum,
    data: Vec<u8>,
    /// What was stored, by its checksum.
    stored: BTreeMap<[u8; 16], u32>,
    /// Where the parts of an archive that is being copied went.
    moved: BTreeMap<Place, u32>,
    names: BTreeMap<Vec<u8>, usize>,
    records: Vec<[Place; PARTS]>,
}

impl Builder {
    /// With the order of bytes in the tables.
    pub fn new(checksum: Checksum, big: bool) -> Self {
        Self {
            big,
            checksum,
            data: Vec::new(),
            stored: BTreeMap::new(),
            moved: BTreeMap::new(),
            names: BTreeMap::new(),
            records: Vec::new(),
        }
    }

    /// Store a part once, and give its offset from the start of the parts.
    fn store(&mut self, data: &[u8]) -> io::Result<u32> {
        let sum = (self.checksum)(data);
        if let Some(&at) = self.stored.get(&sum) {
            return Ok(at);
        }
        let end = self.data.len() + data.len();
        if u32::try_from(end).is_err() {
            return Err(io::Error::from(io::ErrorKind::FileTooLarge));
        }
        let at = self.data.len() as u32;
        self.data.extend(data);
        self.data.resize(end.next_multiple_of(16), 0);
        self.stored.insert(sum, at);
        Ok(at)
    }

    /// Store the parts of a locale, and give its number.
    pub fn locale(&mut self, categories: &Categories) -> io::Result<usize> {
        let mut parts = [(0, 0); PARTS];
        let mut all: Vec<u8> = Vec::new();
        for (n, data) in categories.iter().enumerate() {
            let at = if is_small(n) {
                all.resize(all.len().next_multiple_of(16), 0);
                all.extend(data);
                all.len() - data.len()
            } else {
                self.store(data)? as usize
            };
            parts[PART[n]] = (at as u32, data.len() as u32);
        }
        all.resize(all.len().next_multiple_of(16), 0);
        let from = self.store(&all)?;
        for n in (0..12).filter(|&n| is_small(n)) {
            parts[PART[n]].0 += from;
        }
        parts[ALL] = (from, all.len() as u32);
        self.records.push(parts);
        Ok(self.records.len() - 1)
    }

    /// Store a locale of another archive, and give its number.
    pub fn copy(&mut self, archive: &Archive, entry: &Entry) -> io::Result<usize> {
        let mut parts = entry.parts;
        for (n, place) in entry.parts.into_iter().enumerate() {
            let whole = PART
                .iter()
                .position(|&part| part == n)
                .and_then(|category| entry.shared(category))
                .unwrap_or(place);
            let to = match self.moved.get(&whole) {
                Some(&to) => to,
                None => {
                    let to = self.store(&archive.data(whole)?)?;
                    self.moved.insert(whole, to);
                    to
                }
            };
            parts[n].0 = to + (place.0 - whole.0);
        }
        self.records.push(parts);
        Ok(self.records.len() - 1)
    }

    pub fn name(&mut self, name: &[u8], locale: usize) {
        self.names.insert(name.to_vec(), locale);
    }

    pub fn finish(self) -> io::Result<Vec<u8>> {
        // A table with room to spare finds a name in few steps.
        let grown = |default: u32, needed: usize| default.max(2 * needed as u32 + 1);
        let bytes: usize = self.names.keys().map(|n| n.len() + 1).sum();
        let name_slots = prime(grown(SIZES[0], self.names.len()));
        let text_size = grown(SIZES[1], bytes).next_multiple_of(4);
        let record_slots = grown(SIZES[2], self.records.len());
        let sum_slots = prime(grown(SIZES[3], self.stored.len()));
        let names_at = 4 * HEADER as u32;
        let text_at = names_at + 12 * name_slots;
        let records_at = text_at + text_size;
        let sums_at = records_at + record_slots * RECORD as u32;
        let data_at = (sums_at + 20 * sum_slots).next_multiple_of(16);
        if u64::from(data_at) + self.data.len() as u64 > u64::from(u32::MAX) {
            return Err(io::Error::from(io::ErrorKind::FileTooLarge));
        }

        let mut names = vec![[0; 3]; name_slots as usize];
        let mut text = Vec::new();
        let mut counts = vec![0; self.records.len()];
        for (name, &record) in &self.names {
            let hash = hash(name);
            let slot = free(hash, name_slots, |at| names[at] != [0; 3]);
            let place = records_at + (record * RECORD) as u32;
            names[slot] = [hash, text_at + text.len() as u32, place];
            text.extend(name);
            text.push(0);
            counts[record] += 1;
        }
        let mut sums = vec![([0; 16], 0); sum_slots as usize];
        for (sum, at) in &self.stored {
            let slot = free(hash(sum), sum_slots, |at| sums[at].1 != 0);
            sums[slot] = (*sum, data_at + at);
        }

        let header = [
            MAGIC,
            0,
            names_at,
            self.names.len() as u32,
            name_slots,
            text_at,
            text.len() as u32,
            text_size,
            records_at,
            self.records.len() as u32,
            record_slots,
            sums_at,
            self.stored.len() as u32,
            sum_slots,
        ];
        let mut out = Vec::with_capacity(data_at as usize + self.data.len());
        let words = |out: &mut Vec<u8>, words: &[u32]| {
            out.extend(words.iter().flat_map(|w| {
                if self.big {
                    w.to_be_bytes()
                } else {
                    w.to_le_bytes()
                }
            }));
        };
        words(&mut out, &header);
        words(&mut out, names.as_flattened());
        out.extend(text);
        out.resize(records_at as usize, 0);
        for (parts, count) in self.records.iter().zip(counts) {
            words(&mut out, &[count]);
            for &(at, size) in parts {
                words(&mut out, &[data_at + at, size]);
            }
        }
        out.resize(sums_at as usize, 0);
        for (sum, at) in sums {
            out.extend(sum);
            words(&mut out, &[at]);
        }
        out.resize(data_at as usize, 0);
        out.extend(self.data);
        Ok(out)
    }
}

/// The slots where a hash can be, in steps that depend on it. There are more
/// than two slots.
fn probe(hash: u32, slots: u32) -> impl Iterator<Item = u32> {
    let step = u64::from(1 + hash % (slots - 2));
    iter::successors(Some(hash % slots), move |&slot| {
        Some(((u64::from(slot) + step) % u64::from(slots)) as u32)
    })
}

/// The slot for a hash: the first free one.
fn free(hash: u32, slots: u32, used: impl Fn(usize) -> bool) -> usize {
    let mut slots = probe(hash, slots).map(|slot| slot as usize);
    slots.find(|&slot| !used(slot)).unwrap_or(0)
}

/// The first prime from `n` on, so that the steps reach every slot.
fn prime(n: u32) -> u32 {
    (n | 1..)
        .step_by(2)
        .find(|&n| {
            (3..)
                .step_by(2)
                .take_while(|d| d * d <= n)
                .all(|d| n % d != 0)
        })
        .unwrap_or(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{Builder as Category, File as Compiled};
    use std::io::Write;

    fn archive() -> Vec<u8> {
        let sum = |data: &[u8]| {
            let mut sum = [0u8; 16];
            for (n, b) in data.iter().enumerate() {
                sum[n % 16] = b.wrapping_add(sum[n % 16].rotate_left(3));
            }
            sum
        };
        let mut builder = Builder::new(sum, cfg!(target_endian = "big"));
        for name in ["aa_BB.utf8", "cc_DD.utf8"] {
            let categories = CATEGORIES.map(|category| {
                let mut file = Category::new(category, false);
                file.string(name.as_bytes());
                file.words([1, 2, 3]);
                file.finish()
            });
            let locale = builder.locale(&categories).unwrap();
            builder.name(name.as_bytes(), locale);
        }
        builder.finish().unwrap()
    }

    /// Read every category of every locale, as locale(1) does.
    fn look(file: &mut File, bytes: &[u8]) -> Option<usize> {
        file.set_len(0).unwrap();
        file.rewind().unwrap();
        file.write_all(bytes).unwrap();
        file.rewind().unwrap();
        let archive = Archive::read(file.try_clone().unwrap(), cfg!(target_endian = "big")).ok()?;
        let mut count = 0;
        for (name, entry) in &archive.locales {
            let found = lookup(file, name).ok().flatten();
            assert!(found.is_none_or(|found| found.places() == entry.places()));
            count += usize::from(found.is_some());
            for (n, category) in CATEGORIES.into_iter().enumerate() {
                entry.shared(n);
                let data = archive.data(entry.place(n)).ok()?;
                let compiled = Compiled::parse(category, data).ok()?;
                compiled.strings(1, 5);
                count += usize::from(compiled.string(0) == name && compiled.word(1) == 1);
            }
        }
        Some(count)
    }

    /// Cut the archive, and put extreme values in the words of its header, of
    /// the names in use, and of the locales. An access out of bounds would
    /// panic.
    #[test]
    fn damage_is_an_error_or_another_value() {
        let path = std::env::temp_dir().join(format!("locale-archive-{}", std::process::id()));
        let mut file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let good = archive();
        assert_eq!(look(&mut file, &good), Some(26));
        for length in [0, 3, 4, 55, 56, 900, good.len() - 100] {
            assert_eq!(look(&mut file, &good[..length]), None, "{length}");
        }
        let word = |at: usize| u32::from_ne_bytes(*good[at..].first_chunk().unwrap()) as usize;
        let (names, records, data) = (word(8), word(32), word(44));
        let used = (names..word(20)).step_by(12).filter(|&at| word(at) != 0);
        let words = (0..56)
            .chain(used.flat_map(|at| at..at + 12))
            .chain(records..records + 216)
            .step_by(4);
        for at in words {
            for value in [0, 1, 7, data as u32, 1 << 31, u32::MAX - 7, u32::MAX] {
                let mut bytes = good.clone();
                bytes[at..at + 4].copy_from_slice(&value.to_ne_bytes());
                look(&mut file, &bytes);
            }
        }
    }
}
