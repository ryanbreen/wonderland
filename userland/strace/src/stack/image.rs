//! What a program or a library tells about its code: the functions by name, and how each of them finds its caller. The
//! file is in the form of the System V ABI for 64 bits, with the lowest byte first, as all processors here have it.
//!
//! Whoever is traced chose the file, so nothing in it is taken for granted.
use super::frames::{self, spend, Reader, Row, LARGEST};
use super::helper::Remote;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

/// Where the bytes of a file are.
pub enum Source {
    File(Remote),
    Memory(Vec<u8>),
}
impl Source {
    fn read(&self, offset: u64, length: u64) -> Option<Vec<u8>> {
        let end = offset.checked_add(length)?;
        match self {
            // What is longer than the file would only take memory.
            Self::File(file) => file.read(offset, usize::try_from(length).ok().filter(|_| end <= file.size)?),
            Self::Memory(bytes) => {
                bytes.get(usize::try_from(offset).ok()?..usize::try_from(end).ok()?).map(<[u8]>::to_vec)
            }
        }
    }
    fn size(&self) -> u64 {
        match self {
            Self::File(file) => file.size,
            Self::Memory(bytes) => bytes.len() as u64,
        }
    }
}

/// The numbers of a record in the file.
struct Record<'a>(&'a [u8]);
impl Record<'_> {
    fn number(&self, at: usize, size: u64) -> u64 {
        let mut reader = Reader { bytes: self.0.get(at..).unwrap_or_default(), address: 0 };
        reader.number(size).unwrap_or(0)
    }
    fn u16(&self, at: usize) -> u64 {
        self.number(at, 2)
    }
    fn u32(&self, at: usize) -> u64 {
        self.number(at, 4)
    }
    fn u64(&self, at: usize) -> u64 {
        self.number(at, 8)
    }
}

struct Segment {
    is_code: bool,
    offset: u64,
    address: u64,
    length: u64,
}
struct Section {
    name: u64,
    kind: u64,
    address: u64,
    offset: u64,
    length: u64,
    link: usize,
}
struct Symbol {
    address: u64,
    length: u64,
    /// Where its name begins among the names.
    name: u32,
}

pub struct Image {
    source: Source,
    segments: Vec<Segment>,
    /// The functions in the order of their addresses, with one name for each address.
    symbols: Vec<Symbol>,
    names: Vec<u8>,
    /// Where the record of each function is, by its first instruction.
    records: Vec<(u64, u64)>,
    /// What was found out already.
    rows: HashMap<u64, Option<Rc<Row>>>,
    /// How many bytes of tables may still be read, and how many were.
    left: Cell<u64>,
    pub used: u64,
    /// Whether there was no room for one of them.
    is_short: Cell<bool>,
}

/// The number of a kind of processor in an ELF file.
pub const MACHINE: u64 = if cfg!(target_arch = "x86_64") { 62 } else { 183 };
/// More bytes for a table of a file are not read. A table takes about as much memory as it has bytes.
const LARGEST_TABLE: u64 = 1 << 27;
/// The same for a file whose records have to be looked at one after the other.
const LARGEST_LIST: u64 = 1 << 25;
/// More bytes for the tables of all files are not kept.
pub const LARGEST_SUM: u64 = 1 << 28;
/// The size of a segment and of a section in the tables of the file, which are never longer than 65535 of them.
const SEGMENT: u64 = 56;
const SECTION: u64 = 64;

impl Image {
    /// `left` is how many bytes its tables may have.
    pub fn new(source: Source, machine: u64, left: u64) -> Option<Self> {
        let head = source.read(0, 64)?;
        let is_ours = head.starts_with(b"\x7fELF\x02\x01");
        let head = Record(&head);
        if !is_ours || head.u16(18) != machine {
            return None;
        }
        let mut segments = Vec::new();
        let mut frames = None;
        if head.u16(54) != SEGMENT {
            return None;
        }
        let entries = source.read(head.u64(32), SEGMENT * head.u16(56))?;
        for entry in entries.chunks_exact(SEGMENT as usize) {
            let entry = Record(entry);
            let segment = Segment {
                is_code: entry.u32(4) & 1 != 0,
                offset: entry.u64(8),
                address: entry.u64(16),
                length: entry.u64(32),
            };
            match entry.u32(0) {
                1 => segments.push(segment),
                // PT_GNU_EH_FRAME: a table of the records.
                0x6474_e550 => frames = Some(segment),
                _ => {}
            }
        }
        let mut image = Self {
            source,
            segments,
            symbols: Vec::new(),
            names: Vec::new(),
            records: Vec::new(),
            rows: HashMap::new(),
            left: Cell::new(left),
            used: 0,
            is_short: Cell::new(false),
        };
        let sections = image.sections(&head).unwrap_or_default();
        // SHT_SYMTAB has all symbols, and SHT_DYNSYM those that other files may use.
        for kind in [2, 11] {
            if image.symbols.is_empty() {
                if let Some(table) = sections.iter().find(|section| section.kind == kind) {
                    let _ = image.read_symbols(table, sections.get(table.link));
                }
            }
        }
        if let Some(frames) = frames {
            image.records = image.read_table(&frames).unwrap_or_default();
        }
        if image.records.is_empty() {
            image.records = image.read_frames(&head, &sections).unwrap_or_default();
        }
        image.records.sort_unstable();
        image.used = left - image.left.get();
        Some(image)
    }

    fn sections(&self, head: &Record<'_>) -> Option<Vec<Section>> {
        if head.u16(58) != SECTION {
            return None;
        }
        let entries = self.source.read(head.u64(40), SECTION * head.u16(60))?;
        let entries = entries.chunks_exact(SECTION as usize);
        let section = |entry: &[u8]| {
            let entry = Record(entry);
            Section {
                name: entry.u32(0),
                kind: entry.u32(4),
                address: entry.u64(16),
                offset: entry.u64(24),
                length: entry.u64(32),
                link: entry.u32(40) as usize,
            }
        };
        Some(entries.map(section).collect())
    }
    fn table(&self, offset: u64, length: u64) -> Option<Vec<u8>> {
        if length > LARGEST_TABLE {
            return None;
        }
        let left = self.left.get().checked_sub(length);
        self.is_short.set(self.is_short.get() || left.is_none());
        self.left.set(left?);
        self.source.read(offset, length)
    }

    fn read_symbols(&mut self, table: &Section, names: Option<&Section>) -> Option<()> {
        let names = names?;
        self.names = self.table(names.offset, names.length)?;
        let entries = self.table(table.offset, table.length)?;
        let mut symbols = Vec::new();
        for entry in entries.chunks_exact(24) {
            let entry = Record(entry);
            let (info, section) = (entry.number(4, 1), entry.u16(6));
            // STT_FUNC, STT_GNU_IFUNC, and STT_NOTYPE for functions in assembly that say no more.
            let rank = match (info & 15, info >> 4) {
                _ if section == 0 || section >= 0xff00 => continue,
                (2 | 10, 1) => 0,
                (2 | 10, 2) => 1,
                (2 | 10, _) => 2,
                (0, 1 | 2) => 3,
                _ => continue,
            };
            let name = entry.u32(0) as u32;
            if self.names.get(name as usize).is_some_and(|&first| first != 0) {
                symbols.push((rank, Symbol { address: entry.u64(8), length: entry.u64(16), name }));
            }
        }
        // Of several names for one function, a global one comes first, then as the file has them.
        symbols.sort_by_key(|(rank, symbol)| (symbol.address, *rank));
        symbols.dedup_by_key(|(_, symbol)| symbol.address);
        self.symbols = symbols.into_iter().map(|(_, symbol)| symbol).collect();
        Some(())
    }

    /// .eh_frame_hdr: the records in the order of their functions.
    fn read_table(&self, segment: &Segment) -> Option<Vec<(u64, u64)>> {
        let bytes = self.table(segment.offset, segment.length)?;
        let mut reader = Reader { bytes: &bytes, address: segment.address };
        let encodings = reader.take(4)?;
        if encodings[0] != 1 || encodings[2] == 0xff || encodings[3] == 0xff {
            return None;
        }
        reader.pointer(encodings[1], segment.address)?;
        let count = reader.pointer(encodings[2], segment.address)?;
        // Each has two numbers of 4 bytes, or of 8.
        if count > segment.length / 8 {
            return None;
        }
        let mut records = Vec::new();
        for _ in 0..count {
            let start = reader.pointer(encodings[3], segment.address)?;
            records.push((start, reader.pointer(encodings[3], segment.address)?));
        }
        Some(records)
    }
    /// .eh_frame itself, in a file without a table.
    fn read_frames(&self, head: &Record<'_>, sections: &[Section]) -> Option<Vec<(u64, u64)>> {
        let names = sections.get(head.u16(62) as usize)?;
        let names = self.table(names.offset, names.length)?;
        let is_wanted = |section: &&Section| {
            let name = usize::try_from(section.name).ok().and_then(|at| names.get(at..));
            section.kind != 8 && name.is_some_and(|name| name.starts_with(b".eh_frame\0"))
        };
        let section = sections.iter().find(is_wanted).filter(|section| section.length <= LARGEST_LIST)?;
        let bytes = self.table(section.offset, section.length)?;
        let mut reader = Reader { bytes: &bytes, address: section.address };
        let mut records = Vec::new();
        loop {
            let place = reader.address;
            let Some(record) = reader.record() else {
                return Some(records);
            };
            let common = frames::common_place(record).map(|place| place.wrapping_sub(section.address));
            let common = common.and_then(|at| bytes.get(usize::try_from(at).ok()?..));
            let Some(common) = common else {
                continue;
            };
            let common = Reader { bytes: common, address: 0 }.record();
            if let Some(start) = common.and_then(|common| frames::start(record, common)) {
                records.push((start, place));
            }
        }
    }

    /// The address that the file gives to what is at this offset in it.
    pub fn address(&self, offset: u64) -> Option<u64> {
        let has = |segment: &&Segment| offset.wrapping_sub(segment.offset) < segment.length;
        let mut found = self.segments.iter().filter(has);
        let code = found.clone().find(|segment| segment.is_code);
        let found = code.or_else(|| found.next());
        found.map(|segment| segment.address.wrapping_add(offset.wrapping_sub(segment.offset)))
    }

    /// The function at an address, and where it begins.
    pub fn function(&self, address: u64) -> Option<(&[u8], u64)> {
        let at = self.symbols.partition_point(|symbol| symbol.address <= address).checked_sub(1)?;
        let symbol = &self.symbols[at];
        if symbol.length != 0 && address - symbol.address >= symbol.length {
            return None;
        }
        let name = self.names.get(symbol.name as usize..)?;
        // Nobody shows more of a name, which may have no end.
        let name = &name[..name.len().min(super::LONGEST)];
        let end = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
        Some((&name[..end], symbol.address))
    }

    /// How the function at an address finds its caller. `steps` is what this may still take.
    pub fn row(&mut self, address: u64, steps: &mut u64) -> Option<Rc<Row>> {
        if let Some(row) = self.rows.get(&address) {
            return row.clone();
        }
        let row = self.find_row(address, steps).map(Rc::new);
        if *steps == 0 {
            return row;
        }
        if self.rows.len() >= 1 << 14 {
            self.rows.clear();
        }
        self.rows.insert(address, row.clone());
        row
    }
    fn find_row(&self, address: u64, steps: &mut u64) -> Option<Row> {
        let at = self.records.partition_point(|record| record.0 <= address).checked_sub(1)?;
        let record = self.record(self.records[at].1)?;
        let common = self.record(frames::common_place(reader(&record))?)?;
        spend(steps, (record.0.len() + common.0.len()) as u64 / 16)?;
        frames::row(reader(&record), reader(&common), address, steps)
    }
    /// The record at an address, and the address of what is in it.
    fn record(&self, address: u64) -> Option<(Vec<u8>, u64)> {
        let is_there = |segment: &&Segment| address.wrapping_sub(segment.address) < segment.length;
        let segment = self.segments.iter().find(is_there)?;
        let offset = segment.offset.checked_add(address.wrapping_sub(segment.address))?;
        let left = self.source.size().checked_sub(offset)?;
        let head = self.source.read(offset, left.min(12))?;
        let head = Record(&head);
        let (skipped, length) = match head.u32(0) {
            0xffff_ffff => (12, head.u64(4)),
            length => (4, length),
        };
        let bytes = self.source.read(offset.checked_add(skipped)?, Some(length).filter(|&length| length <= LARGEST)?)?;
        Some((bytes, address.wrapping_add(skipped)))
    }
}

/// The files of the mappings, by where and what they are.
pub type Key = (Vec<u8>, (u64, u64), u64);
/// Files that are kept in mind, if one stack does not need more.
const MOST: usize = 256;
pub struct Images {
    /// Each with the number of the last stack that needed it.
    images: HashMap<Key, (u64, Option<Image>)>,
    /// How many bytes their tables have, and may have.
    used: u64,
    most: u64,
    stack: u64,
}
impl Images {
    pub fn new(most: u64) -> Self {
        Self { images: HashMap::new(), used: 0, most, stack: 0 }
    }
    /// Begin with another stack.
    pub fn begin(&mut self) {
        self.stack += 1;
    }
    pub fn clear(&mut self) {
        self.images.clear();
        self.used = 0;
    }
    /// Drop what this stack did not need until now, and say whether that made room. What it needed stays, because it may
    /// come to the same functions again and again.
    fn drop_others(&mut self) -> bool {
        let before = self.used;
        self.images.retain(|_, (stack, _)| *stack == self.stack);
        self.used = self.images.values().filter_map(|(_, image)| Some(image.as_ref()?.used)).sum();
        self.used < before
    }
    /// The file, which `open` opens the first time.
    pub fn get(&mut self, key: Key, machine: u64, open: impl FnOnce() -> Option<Source>) -> Option<&mut Image> {
        if !self.images.contains_key(&key) {
            if self.images.len() >= MOST {
                self.drop_others();
            }
            let read = |source, used| Image::new(source, machine, self.most.saturating_sub(used));
            let mut image = open().and_then(|source| read(source, self.used));
            if let Some(short) = image.take_if(|image| image.is_short.get()) {
                image = match self.drop_others() {
                    true => Image::new(short.source, machine, self.most.saturating_sub(self.used)),
                    false => Some(short),
                };
            }
            self.used += image.as_ref().map_or(0, |image| image.used);
            self.images.insert(key.clone(), (self.stack, image));
        }
        let (stack, image) = self.images.get_mut(&key)?;
        *stack = self.stack;
        image.as_mut()
    }
}
fn reader((bytes, address): &(Vec<u8>, u64)) -> Reader<'_> {
    Reader { bytes, address: *address }
}
