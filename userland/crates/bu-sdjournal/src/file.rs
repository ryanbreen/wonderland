//! One file of the journal, by "Journal File Format". Nothing in it is believed: every offset is
//! checked, every list goes only forward, and what is damaged is left out.
use crate::hash;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    fs::File as Disk,
    hash::{BuildHasherDefault, Hasher},
    io::{self, Read, Write},
    os::unix::fs::{FileExt, MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
};

pub type Id = [u8; 16];

pub const XZ: u32 = 1;
pub const LZ4: u32 = 1 << 1;
pub const KEYED: u32 = 1 << 2;
pub const ZSTD: u32 = 1 << 3;
pub const COMPACT: u32 = 1 << 4;
/// The names of the flags that keep an older reader away.
pub const INCOMPATIBLE: [(u32, &str); 5] = [
    (XZ, "COMPRESSED-XZ"),
    (LZ4, "COMPRESSED-LZ4"),
    (ZSTD, "COMPRESSED-ZSTD"),
    (KEYED, "KEYED-HASH"),
    (COMPACT, "COMPACT"),
];
pub const SEALED: u32 = 1;
pub const TAIL_BOOT: u32 = 1 << 1;
/// And of those that do not.
pub const COMPATIBLE: [(u32, &str); 3] = [
    (SEALED, "SEALED"),
    (1 << 2, "SEALED_CONTINUOUS"),
    (TAIL_BOOT, "TAIL_ENTRY_BOOT_ID"),
];

/// The state of a file that nobody writes to any more.
pub const ARCHIVED: u8 = 2;

pub const DATA: u8 = 1;
pub const FIELD: u8 = 2;
pub const ENTRY: u8 = 3;
pub const DATA_TABLE: u8 = 4;
pub const FIELD_TABLE: u8 = 5;
pub const ARRAY: u8 = 6;
pub const TAG: u8 = 7;

/// The fields that every file has, and with those that came later.
const OLD_HEADER: usize = 208;
const HEADER: usize = 272;
/// An object's header, and what a DATA and an ENTRY object have before their contents.
const OBJECT: u64 = 16;
const DATA_HEAD: u64 = 64;
const ENTRY_HEAD: u64 = 64;
const TAG_SIZE: u64 = 64;

/// Files are read in pieces of this size.
const PIECE: u64 = 16 << 10;
/// And of a piece only these parts, where one thing here and one there is asked for.
const BLOCK: usize = PIECE as usize / 8;
const ALL: u8 = !0;
/// So much of the fields that several messages share, and at most so many of them.
const SHARED: usize = 8 << 20;
const SLOTS: usize = 1 << 13;
/// The name of a field has at most 64 bytes, and `=` comes after it.
const NAME: u64 = 65;
/// A longer field is left out. A few packed bytes can stand for any length.
const LONGEST: usize = 128 << 20;
/// And so are the fields of a message after so many bytes: each can name the same long one.
const MESSAGE: usize = 2 * LONGEST;
/// A part of the file that is longer than this is looked at for holes before there is memory for it.
const WIDE: usize = 8 * PIECE as usize;
/// An LZ4 block does not grow more than this: each byte of a length stands for at most 255.
const GROWTH: usize = 255;
/// A message has at most so many fields.
const FIELDS: u64 = 1 << 16;

fn long(bytes: &[u8], at: usize) -> u64 {
    let mut all = [0; 8];
    if let Some(found) = bytes.get(at..at + 8) {
        all.copy_from_slice(found);
    }
    u64::from_le_bytes(all)
}
fn word(bytes: &[u8], at: usize) -> u32 {
    long(bytes, at) as u32
}
fn id(bytes: &[u8], at: usize) -> Id {
    let mut id = [0; 16];
    if let Some(found) = bytes.get(at..at + 16) {
        id.copy_from_slice(found);
    }
    id
}

fn wrong(text: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// The start of a file. A number that an older file does not have is None.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Header {
    pub compatible: u32,
    pub incompatible: u32,
    pub state: u8,
    pub file: Id,
    pub machine: Id,
    pub tail_boot: Id,
    pub sequence: Id,
    pub size: u64,
    pub arena: u64,
    pub data_table: u64,
    pub data_table_size: u64,
    pub field_table: u64,
    pub field_table_size: u64,
    pub tail_object: u64,
    pub objects: u64,
    pub entries: u64,
    pub tail_number: u64,
    pub head_number: u64,
    pub array: u64,
    pub head_real: u64,
    pub tail_real: u64,
    pub tail_mono: u64,
    pub data: Option<u64>,
    pub fields: Option<u64>,
    pub tags: Option<u64>,
    pub arrays: Option<u64>,
    pub data_depth: Option<u64>,
    pub field_depth: Option<u64>,
    /// Where the last message is.
    pub tail_entry: Option<u64>,
}
impl Header {
    pub fn read(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() < OLD_HEADER || !bytes.starts_with(b"LPKSHHRH") {
            return Err(wrong("not a file of the journal"));
        }
        let size = long(bytes, 88);
        let later =
            |at: usize| (size >= at as u64 + 8 && bytes.len() >= at + 8).then(|| long(bytes, at));
        let header = Self {
            compatible: word(bytes, 8),
            incompatible: word(bytes, 12),
            state: bytes[16],
            file: id(bytes, 24),
            machine: id(bytes, 40),
            tail_boot: id(bytes, 56),
            sequence: id(bytes, 72),
            size,
            arena: long(bytes, 96),
            data_table: long(bytes, 104),
            data_table_size: long(bytes, 112),
            field_table: long(bytes, 120),
            field_table_size: long(bytes, 128),
            tail_object: long(bytes, 136),
            objects: long(bytes, 144),
            entries: long(bytes, 152),
            tail_number: long(bytes, 160),
            head_number: long(bytes, 168),
            array: long(bytes, 176),
            head_real: long(bytes, 184),
            tail_real: long(bytes, 192),
            tail_mono: long(bytes, 200),
            data: later(208),
            fields: later(216),
            tags: later(224),
            arrays: later(232),
            data_depth: later(240),
            field_depth: later(248),
            tail_entry: later(264),
        };
        if header.incompatible >> INCOMPATIBLE.len() != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "it has features that this program does not know",
            ));
        }
        if size < OLD_HEADER as u64 || size % 8 != 0 {
            return Err(wrong("its header has a wrong size"));
        }
        Ok(header)
    }
    pub fn has(&self, flag: u32) -> bool {
        self.incompatible & flag != 0
    }
}

/// One value of a field, as `NAME=value`.
#[derive(Debug, PartialEq)]
pub struct Field {
    bytes: Vec<u8>,
    name: usize,
}
/// Whether a field can have this name: capital letters, digits, and `_`, and no digit first.
/// Whatever has another name is no field, so that nobody has to clean a name before it is shown.
pub fn is_name(name: &[u8]) -> bool {
    let good = |b: &u8| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_';
    name.len() < NAME as usize
        && name.first().is_some_and(|b| !b.is_ascii_digit())
        && name.iter().all(good)
}

impl Field {
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        let name = bytes.iter().position(|&b| b == b'=')?;
        is_name(&bytes[..name]).then_some(Self { bytes, name })
    }
    pub fn name(&self) -> &[u8] {
        &self.bytes[..self.name]
    }
    pub fn value(&self) -> &[u8] {
        &self.bytes[self.name + 1..]
    }
    pub fn whole(&self) -> &[u8] {
        &self.bytes
    }
}

/// A message: when it came, and where its fields are.
#[derive(Clone, Debug)]
pub struct Entry {
    pub number: u64,
    pub real: u64,
    pub mono: u64,
    pub boot: Id,
    pub hash: u64,
    /// Which journal the number counts in.
    pub sequence: Id,
    /// Where it is in its file.
    pub at: u64,
    pub items: Vec<u64>,
}
impl Entry {
    /// The order of messages from any files. Two that are equal are one message in two files.
    pub fn order(&self, other: &Self) -> Ordering {
        if self.sequence == other.sequence && self.number != other.number {
            return self.number.cmp(&other.number);
        }
        let mono = self.mono.cmp(&other.mono);
        if self.boot == other.boot && mono.is_ne() {
            return mono;
        }
        let real = self.real.cmp(&other.real);
        real.then(mono).then(self.hash.cmp(&other.hash))
    }
}

/// The parts of a DATA object that say who has it.
struct Users {
    first: u64,
    array: u64,
    count: u64,
}

struct Object {
    kind: u8,
    flags: u8,
    size: u64,
}

/// The names of fields that somebody needs.
#[derive(Debug, Default)]
pub struct Names(Option<Vec<String>>);
impl Names {
    pub fn all() -> Rc<Self> {
        Rc::new(Self(None))
    }
    pub fn some(names: Vec<String>) -> Rc<Self> {
        Rc::new(Self(Some(names)))
    }
    pub fn take(&self, name: &[u8]) -> bool {
        let named = |names: &Vec<String>| names.iter().any(|known| known.as_bytes() == name);
        self.0.as_ref().is_none_or(named)
    }
}

/// A field that several messages have. Of the sets of names that were asked for, `yes` has those
/// that take it, and `not` those that do not. If none took it yet, the field is not there.
#[derive(Clone, Default)]
struct Shared {
    at: u64,
    yes: u8,
    not: u8,
    field: Option<Rc<Field>>,
}

/// A piece of the file that is in memory.
#[derive(Default)]
struct Piece {
    index: usize,
    data: Vec<u8>,
    /// Which eighths of it were read.
    has: u8,
    /// Somebody asked for it since the last look for a place.
    used: bool,
}

/// For the numbers of pieces, which need no more than to be spread.
#[derive(Default)]
struct Spread(u64);
impl Hasher for Spread {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u64(b.into()));
    }
    fn write_u64(&mut self, number: u64) {
        self.0 = (self.0 ^ number)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(26);
    }
    fn write_usize(&mut self, number: usize) {
        self.write_u64(number as u64);
    }
}

/// Where the next data or the next hole of a file begins. None if there is no more, and an error
/// where the system or the file system does not tell.
#[cfg(not(target_os = "macos"))]
use bu_sys::seek_extent as extent;
#[cfg(target_os = "macos")]
fn extent(_: &Disk, _: u64, _: bool) -> io::Result<Option<u64>> {
    Err(io::ErrorKind::Unsupported.into())
}

pub struct File {
    pub path: PathBuf,
    disk: Disk,
    pub header: Header,
    /// Bytes of the file that are there.
    length: u64,
    /// Nobody else can find it any more.
    pub gone: bool,
    pieces: Vec<Piece>,
    /// Where a piece of the file is in `pieces`. A file can say that it is longer than any memory,
    /// so only those that are there have a place.
    places: HashMap<usize, usize, BuildHasherDefault<Spread>>,
    hand: usize,
    /// So many pieces stay in memory.
    pub room: usize,
    /// For bytes that are in two pieces.
    joined: Vec<u8>,
    shared: Vec<Shared>,
    sets: Vec<Rc<Names>>,
    weight: usize,
    /// So much was unpacked for the fields of one message that turned out to be damaged.
    spent: usize,
}

/// The parts of a piece in which these bytes are.
fn blocks(from: usize, size: usize) -> u8 {
    let (first, last) = (from / BLOCK, (from + size.max(1) - 1) / BLOCK);
    (ALL << first) & (ALL >> (7 - last.min(7)))
}

fn slot(at: u64) -> usize {
    ((at >> 3).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 51) as usize % SLOTS
}

impl File {
    /// A file that somebody names, by a link too.
    pub fn open(path: &Path) -> io::Result<Self> {
        // What is no file could have this wait for as long as it likes.
        if !std::fs::metadata(path)?.is_file() {
            return Err(wrong("not a regular file"));
        }
        Self::read(path, Disk::open(path)?)
    }

    /// One that is open already.
    pub fn read(path: &Path, disk: Disk) -> io::Result<Self> {
        let data = disk.metadata()?;
        if !data.is_file() {
            return Err(wrong("not a regular file"));
        }
        let mut file = Self {
            path: path.to_owned(),
            disk,
            header: Header::default(),
            length: 0,
            gone: false,
            pieces: Vec::new(),
            places: HashMap::default(),
            hand: 0,
            room: 256,
            joined: Vec::new(),
            shared: Vec::new(),
            sets: Vec::new(),
            weight: 0,
            spent: 0,
        };
        file.refresh()?;
        Ok(file)
    }

    /// Reads the header again, and forgets what may have changed. Says whether messages came.
    pub fn refresh(&mut self) -> io::Result<bool> {
        let mut bytes = Vec::with_capacity(HEADER);
        let mut at = 0;
        while bytes.len() < HEADER {
            let mut part = [0; HEADER];
            let count = self.disk.read_at(&mut part[..HEADER - bytes.len()], at)?;
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&part[..count]);
            at += count as u64;
        }
        let header = Header::read(&bytes)?;
        let more = header.entries != self.header.entries;
        self.header = header;
        let data = self.disk.metadata()?;
        self.length = data.len();
        self.gone = data.nlink() == 0;
        if more {
            self.pieces.clear();
            self.places.clear();
        }
        Ok(more)
    }

    /// What the file takes on the disk.
    pub fn usage(&self) -> u64 {
        self.disk.metadata().map_or(0, |data| data.blocks() * 512)
    }

    /// The device and number that the file keeps under another name.
    pub fn node(&self) -> Option<(u64, u64)> {
        let data = self.disk.metadata().ok()?;
        Some((data.dev(), data.ino()))
    }

    /// Reads what is asked for of a piece, unless it is there, and says where the piece is.
    fn load(&mut self, index: usize, from: usize, size: usize) -> io::Result<usize> {
        let need = blocks(from, size);
        let place = match self.places.get(&index) {
            Some(&place) => place,
            None => self.place(index),
        };
        let piece = &mut self.pieces[place];
        piece.used = true;
        if piece.has & need == need {
            return Ok(place);
        }
        // Where one thing after the other is read, the rest is needed too.
        let near = [index.wrapping_sub(1), index + 1];
        let whole = |index: &usize| {
            let place = self.places.get(index);
            place.is_some_and(|&place| self.pieces[place].has == ALL)
        };
        let all = self.pieces[place].has != 0 || near.iter().any(whole);
        let need = if all { ALL } else { need };
        let piece = &mut self.pieces[place];
        let from = need.trailing_zeros() as usize * BLOCK;
        let to = (8 - need.leading_zeros() as usize) * BLOCK;
        let to = to.min(piece.data.len());
        let from = from.min(to);
        let start = index as u64 * PIECE + from as u64;
        self.disk.read_exact_at(&mut piece.data[from..to], start)?;
        piece.has |= need;
        Ok(place)
    }

    /// Finds a place for a piece that is not there.
    fn place(&mut self, index: usize) -> usize {
        let start = index as u64 * PIECE;
        let size = self.length.saturating_sub(start).min(PIECE) as usize;
        let place = if self.pieces.len() < self.room.max(2) {
            self.pieces.push(Piece::default());
            self.pieces.len() - 1
        } else {
            // One that nobody asked for since the hand was here goes.
            loop {
                self.hand = (self.hand + 1) % self.pieces.len();
                let piece = &mut self.pieces[self.hand];
                if !std::mem::take(&mut piece.used) {
                    self.places.remove(&piece.index);
                    break self.hand;
                }
            }
        };
        let piece = &mut self.pieces[place];
        (piece.index, piece.has) = (index, 0);
        piece.data.resize(size, 0);
        self.places.insert(index, place);
        place
    }

    /// Whether these bytes are on the disk, and not for the most part a hole, which takes nothing
    /// there and could take all memory here.
    fn there(&self, at: u64, size: usize) -> bool {
        let end = at.saturating_add(size as u64);
        let (mut from, mut found) = (at, 0);
        while from < end {
            let data = match extent(&self.disk, from, false) {
                Ok(Some(data)) if data < end => data,
                Ok(_) => break,
                // Nobody knows.
                Err(_) => return true,
            };
            let hole = extent(&self.disk, data, true).ok().flatten();
            let hole = hole.filter(|&hole| hole > data).unwrap_or(end).min(end);
            found += hole - data;
            from = hole;
        }
        found >= size as u64 / 2
    }

    /// Bytes of the file.
    fn view(&mut self, at: u64, size: usize) -> io::Result<&[u8]> {
        let end = at
            .checked_add(size as u64)
            .filter(|&end| end <= self.length);
        let end = end.ok_or_else(|| wrong("a part lies behind the end"))?;
        if size == 0 {
            return Ok(&[]);
        }
        let (index, from) = ((at / PIECE) as usize, (at % PIECE) as usize);
        let short = || wrong("the file became shorter");
        if from + size <= PIECE as usize {
            let place = self.load(index, from, size)?;
            return self.pieces[place]
                .data
                .get(from..from + size)
                .ok_or_else(short);
        }
        let mut joined = std::mem::take(&mut self.joined);
        joined.clear();
        joined.shrink_to(WIDE);
        if size > WIDE {
            if !self.there(at, size) {
                return Err(wrong("a part is not there"));
            }
            // So much is read once, and does not drive out all others.
            joined.resize(size, 0);
            self.disk.read_exact_at(&mut joined, at)?;
        }
        let mut at = at + joined.len() as u64;
        while at < end {
            let from = (at % PIECE) as usize;
            let count = (PIECE as usize - from).min((end - at) as usize);
            let place = self.load((at / PIECE) as usize, from, count)?;
            let part = self.pieces[place].data.get(from..from + count);
            joined.extend_from_slice(part.ok_or_else(short)?);
            at += count as u64;
        }
        self.joined = joined;
        Ok(&self.joined)
    }

    fn some<const N: usize>(&mut self, at: u64) -> io::Result<[u8; N]> {
        let mut all = [0; N];
        all.copy_from_slice(self.view(at, N)?);
        Ok(all)
    }

    fn object(&mut self, at: u64) -> io::Result<Object> {
        if at % 8 != 0 || at < self.header.size {
            return Err(wrong("an object is out of place"));
        }
        let head = self.view(at, 16)?;
        let (kind, flags, size) = (head[0], head[1], long(head, 8));
        let end = at.checked_add(size).filter(|&end| end <= self.length);
        if size < OBJECT || end.is_none() {
            return Err(wrong("an object has a wrong size"));
        }
        Ok(Object { kind, flags, size })
    }

    fn known(&mut self, at: u64, kind: u8, least: u64) -> io::Result<Object> {
        let object = self.object(at)?;
        if object.kind != kind || object.size < least {
            return Err(wrong("an object is of another kind"));
        }
        Ok(object)
    }

    pub fn entry(&mut self, at: u64) -> io::Result<Entry> {
        let object = self.known(at, ENTRY, ENTRY_HEAD)?;
        let compact = self.header.has(COMPACT);
        let step = if compact { 4 } else { 16 };
        let count = (object.size - ENTRY_HEAD) / step;
        if count > FIELDS {
            return Err(wrong("a message has too many fields"));
        }
        let sequence = self.header.sequence;
        let bytes = self.view(at, (ENTRY_HEAD + count * step) as usize)?;
        let (head, items) = bytes.split_at(ENTRY_HEAD as usize);
        let item = |part: &[u8]| match *part {
            [a, b, c, d] => u64::from(u32::from_le_bytes([a, b, c, d])),
            _ => long(part, 0),
        };
        let mut all = Vec::with_capacity(count as usize);
        all.extend(
            items
                .chunks_exact(step as usize)
                .map(item)
                .filter(|&at| at != 0),
        );
        Ok(Entry {
            number: long(head, 16),
            real: long(head, 24),
            mono: long(head, 32),
            boot: id(head, 40),
            hash: long(head, 56),
            sequence,
            at,
            items: all,
        })
    }

    /// The number and the epoch of a seal.
    pub fn seal(&mut self, at: u64) -> io::Result<(u64, u64)> {
        self.known(at, TAG, TAG_SIZE)?;
        let both = self.some::<16>(at + 16)?;
        Ok((long(&both, 0), long(&both, 8)))
    }

    /// The time of a message, for a search.
    fn real(&mut self, at: u64) -> io::Result<u64> {
        self.known(at, ENTRY, ENTRY_HEAD)?;
        Ok(long(&self.some::<8>(at + 24)?, 0))
    }

    fn head(&self) -> u64 {
        // The compact form keeps the last array of the messages here.
        DATA_HEAD + if self.header.has(COMPACT) { 8 } else { 0 }
    }

    /// The field at this place.
    pub fn field(&mut self, at: u64) -> io::Result<Rc<Field>> {
        let field = Field::new(self.unpack(at, LONGEST)?);
        Ok(Rc::new(field.ok_or_else(|| wrong("a field has no name"))?))
    }

    /// The fields at these places that have the names. One that is damaged is left out.
    pub fn fields(&mut self, places: &[u64], names: &Rc<Names>) -> Vec<Rc<Field>> {
        let set = match self.sets.iter().position(|set| Rc::ptr_eq(set, names)) {
            Some(set) => set,
            None => {
                if self.sets.len() == 8 {
                    self.sets.clear();
                    self.shared.clear();
                }
                self.sets.push(names.clone());
                self.sets.len() - 1
            }
        };
        let mut found = Vec::new();
        let mut size = 0;
        self.spent = 0;
        for &at in places {
            if let Ok(Some(field)) = self.one(at, names, 1 << set) {
                size += field.bytes.len();
                if size > MESSAGE {
                    break;
                }
                found.push(field);
            }
            // What is damaged only at its end has taken its time, too.
            if self.spent > MESSAGE {
                break;
            }
        }
        found
    }

    /// One of them, if it has one of the names. A value is not unpacked for its name, and one
    /// that several messages have is read once.
    fn one(&mut self, at: u64, names: &Names, set: u8) -> io::Result<Option<Rc<Field>>> {
        if let Some(shared) = self
            .shared
            .get_mut(slot(at))
            .filter(|shared| shared.at == at)
        {
            if shared.not & set != 0 {
                return Ok(None);
            }
            if let Some(field) = &shared.field {
                if shared.yes & set != 0 || names.take(field.name()) {
                    shared.yes |= set;
                    return Ok(Some(field.clone()));
                }
                shared.not |= set;
                return Ok(None);
            }
        }
        let head = self.head();
        let size = self.known(at, DATA, head)?.size;
        let start = self.view(at, size.min(head + NAME) as usize)?;
        let (packed, count) = (start[1] != 0, long(start, 56));
        let start = match packed {
            false => &start[head as usize..],
            true => &self.unpack(at, NAME as usize)?,
        };
        let name = start.iter().position(|&b| b == b'=');
        // A longer name is none that anybody looks for.
        let wanted = names.take(&start[..name.unwrap_or(start.len())]);
        // One that is damaged is left out from here on, like one that nobody wants.
        let field = wanted.then(|| self.field(at).ok()).flatten();
        if count > 1 {
            let weight = field.as_ref().map_or(0, |field| field.bytes.len()) + 64;
            self.weight += weight;
            if self.weight > SHARED || self.shared.is_empty() {
                self.shared.clear();
                self.shared.resize(SLOTS, Shared::default());
                self.weight = weight;
            }
            let shared = &mut self.shared[slot(at)];
            if shared.at != at {
                *shared = Shared {
                    at,
                    ..Shared::default()
                };
            }
            match &field {
                Some(_) => (shared.field, shared.yes) = (field.clone(), shared.yes | set),
                None => shared.not |= set,
            }
        }
        Ok(field)
    }

    /// At most so much of what a DATA object has.
    fn unpack(&mut self, at: u64, most: usize) -> io::Result<Vec<u8>> {
        let head = self.head();
        let object = self.known(at, DATA, head)?;
        let size = usize::try_from(object.size - head).unwrap_or(usize::MAX);
        match u32::from(object.flags) {
            0 => Ok(self.view(at + head, size.min(most))?.to_vec()),
            _ if size > LONGEST => Err(wrong("a packed field is too long")),
            flags => {
                let mut spent = 0;
                let done = expand(self.view(at + head, size)?, flags, most, &mut spent);
                self.spent += if done.is_err() { spent } else { 0 };
                done
            }
        }
    }

    fn users(&mut self, at: u64) -> io::Result<Users> {
        self.known(at, DATA, self.head())?;
        let head = self.some::<24>(at + 40)?;
        Ok(Users {
            first: long(&head, 0),
            array: long(&head, 8),
            count: long(&head, 16),
        })
    }

    /// The places of messages that a chain of arrays has, up to so many. They only go up.
    fn chain(&mut self, mut at: u64, most: u64, found: &mut Vec<u64>) {
        let step = if self.header.has(COMPACT) { 4 } else { 8 };
        let mut before = 0;
        let most = most.min(self.length / ENTRY_HEAD);
        while at > before && (found.len() as u64) < most {
            let Ok(object) = self.known(at, ARRAY, 24) else {
                return;
            };
            let Ok(next) = self.some::<8>(at + 16) else {
                return;
            };
            let left = most - found.len() as u64;
            let size = ((object.size - 24) / step).min(left) * step;
            let mut last = found.last().copied().unwrap_or(0);
            let mut end = false;
            let (from, to) = (at + 24, at + 24 + size);
            let mut part = from;
            while part < to && !end {
                let count = (PIECE - part % PIECE).min(to - part);
                let Ok(items) = self.view(part, count as usize) else {
                    return;
                };
                for item in items.chunks_exact(step as usize) {
                    let item = match *item {
                        [a, b, c, d] => u64::from(u32::from_le_bytes([a, b, c, d])),
                        _ => long(item, 0),
                    };
                    // Zeros follow the last one.
                    if item <= last {
                        end = true;
                        break;
                    }
                    found.push(item);
                    last = item;
                }
                part += count;
            }
            if end {
                return;
            }
            before = at;
            at = long(&next, 0);
        }
    }

    /// The places of all messages, in the order in which they came.
    pub fn all(&mut self) -> Vec<u64> {
        let mut found = Vec::new();
        self.chain(self.header.array, self.header.entries, &mut found);
        found
    }

    /// How many messages have the field, as it says. None if it has a list of more than these.
    pub fn count(&mut self, at: u64) -> Option<u64> {
        let users = self.users(at).ok()?;
        (users.count > 1 || users.array == 0).then_some(users.count)
    }

    /// The places of the messages that have the field at this place.
    pub fn with(&mut self, at: u64) -> Vec<u64> {
        let Ok(users) = self.users(at) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        if users.first != 0 && users.count != 0 {
            found.push(users.first);
            self.chain(users.array, users.count, &mut found);
        }
        found
    }

    fn hash(&self, data: &[u8]) -> u64 {
        if self.header.has(KEYED) {
            hash::sip(&self.header.file, data)
        } else {
            hash::lookup3(data)
        }
    }

    /// The first object of a hash table's chain, and the hash.
    fn cell(&mut self, table: u64, size: u64, data: &[u8]) -> io::Result<(u64, u64)> {
        let hash = self.hash(data);
        let cells = size / 16;
        if cells == 0 || size > self.length {
            return Err(wrong("a table is empty"));
        }
        let head = self.some::<8>(table.saturating_add(hash % cells * 16))?;
        Ok((long(&head, 0), hash))
    }

    /// Where the object with these contents is.
    fn lookup(&mut self, kind: u8, data: &[u8]) -> io::Result<Option<u64>> {
        let header = &self.header;
        let (table, size) = match kind {
            DATA => (header.data_table, header.data_table_size),
            _ => (header.field_table, header.field_table_size),
        };
        let (mut at, hash) = self.cell(table, size, data)?;
        let mut before = 0;
        while at > before {
            self.known(at, kind, 40)?;
            let head = self.some::<16>(at + 16)?;
            if long(&head, 0) == hash {
                let same = match kind {
                    DATA => self.unpack(at, data.len() + 1)? == data,
                    _ => self.name(at)? == data,
                };
                if same {
                    return Ok(Some(at));
                }
            }
            before = at;
            at = long(&head, 8);
        }
        Ok(None)
    }

    /// Where the field with this value is, as `NAME=value`.
    pub fn find(&mut self, whole: &[u8]) -> Option<u64> {
        self.lookup(DATA, whole).ok().flatten()
    }

    fn name(&mut self, at: u64) -> io::Result<Vec<u8>> {
        let object = self.known(at, FIELD, 40)?;
        let size = (object.size - 40).min(1024) as usize;
        Ok(self.view(at + 40, size)?.to_vec())
    }

    /// The heads of the chains in a hash table. A table can say that it has more cells than there
    /// are, so those in a hole of the file are not looked at one by one.
    fn heads(&mut self, table: u64, size: u64) -> Vec<u64> {
        let end = table.saturating_add(size).min(self.length);
        let mut heads = Vec::new();
        let (mut at, mut empty) = (table, 0);
        while at.checked_add(16).is_some_and(|next| next <= end) {
            let Ok(head) = self.some::<8>(at) else {
                break;
            };
            at += 16;
            match long(&head, 0) {
                0 => empty += 16,
                head => {
                    heads.push(head);
                    empty = 0;
                }
            }
            if empty >= PIECE {
                empty = 0;
                match extent(&self.disk, at, false) {
                    Ok(Some(data)) => at += data.saturating_sub(at) / 16 * 16,
                    Ok(None) => break,
                    Err(_) => {}
                }
            }
        }
        heads
    }

    /// The names of the fields there are.
    pub fn names(&mut self) -> Vec<Vec<u8>> {
        let (table, size) = (self.header.field_table, self.header.field_table_size);
        let mut names = Vec::new();
        // Chains that join have the rest in common.
        let mut known = HashSet::new();
        for mut at in self.heads(table, size) {
            let mut before = 0;
            while at > before && known.insert(at) {
                let Ok(name) = self.name(at) else {
                    break;
                };
                if is_name(&name) {
                    names.push(name);
                }
                let Ok(next) = self.some::<8>(at + 24) else {
                    break;
                };
                before = at;
                at = long(&next, 0);
            }
        }
        names
    }

    /// The places of all values that a field has.
    pub fn values(&mut self, name: &[u8]) -> Vec<u64> {
        let Ok(Some(field)) = self.lookup(FIELD, name) else {
            return Vec::new();
        };
        let mut values = Vec::new();
        let Ok(head) = self.some::<8>(field + 32) else {
            return values;
        };
        // Each new value comes before the others, so the places go down.
        let (mut at, mut before) = (long(&head, 0), u64::MAX);
        while at != 0 && at < before {
            if self.known(at, DATA, self.head()).is_err() {
                break;
            }
            values.push(at);
            let Ok(next) = self.some::<8>(at + 32) else {
                break;
            };
            before = at;
            at = long(&next, 0);
        }
        values
    }

    /// How many of these messages are older than the time.
    pub fn before(&mut self, list: &[u64], time: u64) -> usize {
        list.partition_point(|&at| self.real(at).is_ok_and(|real| real < time))
    }

    /// Every object after the other, with its kind and size, until `take` says that it is enough.
    pub fn objects(
        &mut self,
        take: &mut dyn FnMut(&mut Self, u64, u8, u64) -> bool,
    ) -> io::Result<()> {
        let mut at = self.header.size;
        while at <= self.header.tail_object {
            let object = self.object(at)?;
            if !take(self, at, object.kind, object.size) {
                break;
            }
            at += object.size.next_multiple_of(8);
        }
        Ok(())
    }

    /// The contents of a DATA object as they are, with the name.
    pub fn data(&mut self, at: u64) -> io::Result<Vec<u8>> {
        self.unpack(at, LONGEST)
    }

    /// The places of all values that the hash table finds, in the order of the file. Where two
    /// chains join, that one is there twice.
    pub fn all_data(&mut self) -> Vec<u64> {
        let (table, size) = (self.header.data_table, self.header.data_table_size);
        let mut found = Vec::new();
        let mut known = HashSet::new();
        for mut at in self.heads(table, size) {
            let mut before = 0;
            while at > before {
                if self.known(at, DATA, self.head()).is_err() {
                    break;
                }
                found.push(at);
                if !known.insert(at) {
                    break;
                }
                let Ok(next) = self.some::<8>(at + 24) else {
                    break;
                };
                before = at;
                at = long(&next, 0);
            }
        }
        found.sort_unstable();
        found
    }

    /// Whether each chain of a hash table has the objects that belong to it, and ends with the one
    /// that the table names as its last.
    pub fn is_whole_table(&mut self, kind: u8) -> bool {
        let header = &self.header;
        let (table, size, own) = match kind {
            DATA => (header.data_table, header.data_table_size, DATA_TABLE),
            _ => (header.field_table, header.field_table_size, FIELD_TABLE),
        };
        let object = self.known(table.saturating_sub(16), own, 16);
        if !object.is_ok_and(|object| object.size.checked_sub(16) == Some(size)) {
            return false;
        }
        let cells = size / 16;
        let there = table
            .checked_add(size)
            .is_some_and(|end| end <= self.length);
        if !there || cells == 0 {
            return false;
        }
        (0..cells).all(|cell| {
            let Ok(ends) = self.some::<16>(table + cell * 16) else {
                return false;
            };
            let (mut at, tail, mut before) = (long(&ends, 0), long(&ends, 8), 0);
            while at > before {
                let least = if kind == DATA { self.head() } else { 40 };
                let next = self.known(at, kind, least);
                let Ok(next) = next.and_then(|_| self.some::<16>(at + 16)) else {
                    return false;
                };
                if long(&next, 0) % cells != cell {
                    return false;
                }
                before = at;
                at = long(&next, 8);
            }
            at == 0 && before == tail
        })
    }

    /// Whether the header has nothing where nothing may be, and nothing that is unknown here.
    pub fn has_known_header(&mut self) -> bool {
        let known = COMPATIBLE.iter().fold(0, |all, (flag, _)| all | flag);
        let rest = self.some::<7>(17);
        // The list that has the last message, in a file that is new enough to name it.
        let list = match self.header.tail_entry {
            Some(_) => self.some::<8>(256).map_or(1, |list| word(&list, 0)),
            None => 0,
        };
        self.header.compatible & !known == 0
            && self.header.state <= 2
            && rest.is_ok_and(|rest| rest == [0; 7])
            && (list == 0 || self.known(list.into(), ARRAY, 24).is_ok())
    }

    /// Whether a name or a value is followed by a value of this name, or by nothing.
    pub fn leads_on(&mut self, at: u64) -> bool {
        let next = self.some::<8>(at + 32).map_or(1, |next| long(&next, 0));
        next == 0 || self.known(next, DATA, self.head()).is_ok()
    }

    /// Whether the file is as long as it says.
    pub fn is_all_there(&self) -> bool {
        let end = self.header.size.checked_add(self.header.arena);
        end.is_some_and(|end| end <= self.length)
    }

    /// Whether the hash of an object is that of its contents.
    pub fn whole(&mut self, at: u64, kind: u8) -> io::Result<bool> {
        let hash = long(&self.some::<8>(at + 16)?, 0);
        let data = match kind {
            DATA => self.unpack(at, LONGEST)?,
            _ => self.name(at)?,
        };
        Ok(self.hash(&data) == hash)
    }
}

/// Takes at most so many bytes, and ends the decoder there.
struct Most<'a>(&'a mut Vec<u8>, usize);
impl Write for Most<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let room = self.1 - self.0.len();
        if room == 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let count = data.len().min(room);
        self.0.extend_from_slice(&data[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Expands the contents of a DATA object, up to so many bytes. `spent` is what was expanded for it,
/// also if that failed in the end.
fn expand(packed: &[u8], flags: u32, most: usize, spent: &mut usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let done = match flags {
        1 => {
            let mut meter = bu_xz::Meter::default();
            let options = bu_xz::Options {
                format: bu_xz::Format::Xz,
                threads: 1,
                // The largest dictionary that a preset of xz has takes half of it.
                memory: 128 << 20,
                ..Default::default()
            };
            bu_xz::decode(packed, Most(&mut out, most), options, &mut meter)
        }
        2 => {
            // The size of the contents, and then one block without a frame.
            let size = usize::try_from(long(packed, 0)).unwrap_or(usize::MAX);
            let block = packed
                .get(8..)
                .ok_or_else(|| wrong("a packed field is cut off"))?;
            if size > LONGEST {
                return Err(wrong("a packed field is too long"));
            }
            if size / GROWTH > block.len() {
                return Err(wrong("a packed field has less than it says"));
            }
            *spent = size;
            let mut window = bu_lz4::block::Window::new(size, false);
            let found = window
                .expand(block)
                .map_err(|_| wrong("a packed field is damaged"))?;
            out.extend_from_slice(&found[..found.len().min(most)]);
            Ok(())
        }
        4 => bu_zstd::decode(packed.take(packed.len() as u64), Most(&mut out, most)),
        _ => return Err(wrong("a field is packed in an unknown way")),
    };
    *spent = out.len().max(*spent);
    match done {
        // The end that was asked for.
        Err(_) if out.len() == most => Ok(out),
        Err(e) => Err(e),
        Ok(()) => Ok(out),
    }
}
