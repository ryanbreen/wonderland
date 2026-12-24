//! The archive of many locales in one file. A header gives the place of a
//! hash table of names, the names, a table of locales, and a hash table of
//! checksums; the compiled categories follow.
use crate::format::{string, CATEGORIES};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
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

/// An archive that is being read.
pub struct Archive {
    file: File,
    size: u64,
    pub locales: BTreeMap<Vec<u8>, Entry>,
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

impl Archive {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::read(File::open(path)?)
    }

    pub fn read(mut file: File) -> io::Result<Self> {
        let short = |_| invalid("cannot read archive header");
        let mut header = [0; 4 * HEADER];
        file.read_exact(&mut header).map_err(short)?;
        let magic = [header[0], header[1], header[2], header[3]];
        let big = if u32::from_le_bytes(magic) == MAGIC {
            false
        } else if u32::from_be_bytes(magic) == MAGIC {
            true
        } else {
            return Err(invalid("bad magic value in archive header"));
        };
        if big != cfg!(target_endian = "big") {
            return Err(invalid("bad magic value in archive header"));
        }
        let mut head = [0; HEADER];
        for (word, bytes) in head.iter_mut().zip(header.as_chunks::<4>().0) {
            *word = u32::from_ne_bytes(*bytes);
        }
        let [_, _, names, _, name_slots, _, _, _, records, _, record_slots, sums, _, _] = head;
        if sums > MAX_TABLES {
            return Err(invalid("archive tables are too large"));
        }
        let mut tables = vec![0; sums as usize];
        file.rewind()?;
        file.read_exact(&mut tables).map_err(short)?;
        let size = file.metadata()?.len();
        let words = |at: u64, count: usize| -> Option<Vec<u32>> {
            let bytes = tables.get(usize::try_from(at).ok()?..)?.get(..4 * count)?;
            Some(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&b| u32::from_ne_bytes(b))
                    .collect(),
            )
        };
        let record = |at: u32| -> Option<Entry> {
            if at < records || u64::from(at) >= u64::from(records) + u64::from(record_slots) * 108 {
                return None;
            }
            let words = words(at.into(), 1 + 2 * PARTS)?;
            let mut parts = [(0, 0); PARTS];
            for (part, place) in parts.iter_mut().zip(words[1..].as_chunks::<2>().0) {
                *part = (place[0], place[1]);
                if u64::from(place[0]) + u64::from(place[1]) > size {
                    return None;
                }
            }
            Some(Entry { parts })
        };
        let mut locales = BTreeMap::new();
        for slot in 0..u64::from(name_slots) {
            let at = u64::from(names) + 12 * slot;
            let entry = words(at, 3).ok_or_else(|| invalid("archive header is damaged"))?;
            let (name, place) = (entry[1], entry[2]);
            if name == 0 || place == 0 {
                continue;
            }
            let name = tables.get(name as usize..).map(string);
            let (Some(name), Some(entry)) = (name, record(place)) else {
                return Err(invalid("archive header is damaged"));
            };
            locales.insert(name.to_vec(), entry);
        }
        Ok(Self {
            file,
            size,
            locales,
        })
    }

    /// How many names have a part.
    pub fn names(&self, place: Place) -> usize {
        self.locales
            .values()
            .filter(|entry| entry.parts.contains(&place))
            .count()
    }

    pub fn data(&self, (at, size): Place) -> io::Result<Vec<u8>> {
        if u64::from(at) + u64::from(size) > self.size {
            return Err(invalid("archive is damaged"));
        }
        let mut data = vec![0; size as usize];
        let mut file = &self.file;
        file.seek(SeekFrom::Start(at.into()))?;
        file.read_exact(&mut data)?;
        Ok(data)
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
        let sums_at = records_at + record_slots * (4 + 8 * PARTS as u32);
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
            let place = records_at + record as u32 * (4 + 8 * PARTS as u32);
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

/// The slot for a hash: the first free one in steps that depend on it.
fn free(hash: u32, slots: u32, used: impl Fn(usize) -> bool) -> usize {
    let step = 1 + hash % (slots - 2);
    let mut slot = hash % slots;
    while used(slot as usize) {
        slot = (slot + step) % slots;
    }
    slot as usize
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
        let archive = Archive::read(file.try_clone().unwrap()).ok()?;
        let mut count = 0;
        for (name, entry) in &archive.locales {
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
        assert_eq!(look(&mut file, &good), Some(24));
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
