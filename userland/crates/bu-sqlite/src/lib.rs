//! A reader of the tables of an SQLite 3 database, written from the description of the
//! file at sqlite.org/fileformat2.html. It never writes, and takes no lock.
//!
//! The files are read whole. The database is read a second time in pieces, to compare, and
//! all of it again when another program wrote meanwhile.
//! A rollback journal has the pages as they were before a transaction that is going on or
//! that a crash cut short, so its pages go before those of the database. The pages of a
//! write-ahead log do so up to the last transaction that is complete in it.
//!
//! The file can come from anybody. Each page is used once at most, so no file gives more
//! than about its own size, and no loop of pages goes on for ever.
#![forbid(unsafe_code)]
use std::{
    borrow::Cow,
    collections::HashMap,
    ffi::OsString,
    fs::File,
    io::{self, Read},
    path::Path,
    time::{Duration, SystemTime},
};

mod schema;
#[cfg(test)]
mod tests;

const MAGIC: &[u8; 16] = b"SQLite format 3\0";
const HEADER: usize = 100;
/// The largest file that is read.
const LARGEST: u64 = 1 << 30;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Integer(i64),
    /// A column of type REAL has its whole numbers as Integer.
    Real(f64),
    /// Text in UTF-8, as far as the file holds valid text.
    Text(Vec<u8>),
    Blob(Vec<u8>),
}
impl Value {
    pub fn integer(&self) -> Option<i64> {
        match self {
            Self::Integer(n) => Some(*n),
            _ => None,
        }
    }
    /// The bytes of a text, and none for a value of another kind.
    pub fn into_text(self) -> Vec<u8> {
        match self {
            Self::Text(text) => text,
            _ => Vec::new(),
        }
    }
}

/// Whether a file starts as a database does.
pub fn is_database(path: &Path) -> bool {
    let mut start = [0; 16];
    let regular = path.metadata().is_ok_and(|data| data.is_file());
    regular && File::open(path).and_then(|mut file| file.read_exact(&mut start)).is_ok() && start == *MAGIC
}

pub struct Database {
    bytes: Vec<u8>,
    /// Pages of the journal or of the write-ahead log that go before those of the file.
    over: HashMap<u32, Vec<u8>>,
    size: usize,
    /// The bytes of a page that hold data.
    usable: usize,
    pages: u32,
    encoding: u32,
}

/// The files beside the database.
#[derive(PartialEq)]
struct Beside {
    journal: Vec<u8>,
    log: Vec<u8>,
}

/// What tells that another program wrote to a database.
#[derive(PartialEq)]
struct Look {
    start: Vec<u8>,
    beside: Beside,
    written: Option<SystemTime>,
}

fn error(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}
fn damaged() -> io::Error {
    error("the database is damaged")
}
fn number(bytes: &[u8], at: usize) -> io::Result<u32> {
    let bytes = bytes.get(at..at + 4).ok_or_else(damaged)?;
    Ok(bytes.iter().fold(0, |n, &b| n << 8 | u32::from(b)))
}
fn short(bytes: &[u8], at: usize) -> io::Result<usize> {
    let bytes = bytes.get(at..at + 2).ok_or_else(damaged)?;
    Ok(usize::from(bytes[0]) << 8 | usize::from(bytes[1]))
}
/// A number of 1 to 9 bytes, and what follows it.
fn varint(bytes: &[u8]) -> io::Result<(u64, &[u8])> {
    let mut n = 0;
    for (i, &byte) in bytes.iter().take(9).enumerate() {
        if i == 8 {
            return Ok((n << 8 | u64::from(byte), &bytes[9..]));
        }
        n = n << 7 | u64::from(byte & 127);
        if byte < 128 {
            return Ok((n, &bytes[i + 1..]));
        }
    }
    Err(damaged())
}

fn whole(path: &Path) -> io::Result<Vec<u8>> {
    let data = path.metadata()?;
    if !data.is_file() {
        return Err(error("not a regular file"));
    }
    let mut bytes = Vec::new();
    if data.len() <= LARGEST {
        // Growing step by step could hold a second copy for a while.
        bytes.try_reserve_exact(data.len() as usize)?;
        File::open(path)?.take(LARGEST + 1).read_to_end(&mut bytes)?;
    }
    if data.len().max(bytes.len() as u64) > LARGEST {
        return Err(error("the database is larger than 1 GiB"));
    }
    Ok(bytes)
}
/// Whether a file holds these bytes and no others. It is never in memory as a whole.
fn same(mut file: impl Read, bytes: &[u8]) -> io::Result<bool> {
    let mut piece = vec![0; 1 << 16];
    let mut rest = bytes;
    loop {
        let size = match file.read(&mut piece) {
            Ok(0) => return Ok(rest.is_empty()),
            Ok(size) => size,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        match rest.strip_prefix(&piece[..size]) {
            Some(after) => rest = after,
            None => return Ok(false),
        }
    }
}
impl Beside {
    fn read(path: &Path) -> io::Result<Self> {
        let file = |end: &str| {
            let mut name = OsString::from(path);
            name.push(end);
            match whole(Path::new(&name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
                other => other,
            }
        };
        Ok(Self { journal: file("-journal")?, log: file("-wal")? })
    }
}

/// Read a database, and what is beside it, at a moment when no transaction is going on that
/// nothing beside it tells of.
fn settled(
    mut look: impl FnMut() -> io::Result<Look>,
    mut read: impl FnMut() -> io::Result<Vec<u8>>,
    mut same: impl FnMut(&[u8]) -> io::Result<bool>,
) -> io::Result<(Vec<u8>, Beside)> {
    for turn in 0..100 {
        if turn > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        // A program that writes keeps its journal until its last write to the database, which
        // then has another number in its header. A log is copied into the database before it
        // starts anew. One that takes its transaction back leaves the header and the files
        // beside the database as they were, though, and a page of it can have been read
        // meanwhile. So the database is read twice, and the look between the two finds the
        // journal of a transaction that both would see.
        let before = look()?;
        let bytes = read()?;
        if bytes.starts_with(&before.start) && look()? == before && same(&bytes)? && look()? == before {
            return Ok((bytes, before.beside));
        }
    }
    Err(io::Error::new(io::ErrorKind::WouldBlock, "another program is writing to the database"))
}

impl Database {
    pub fn open(path: &Path) -> io::Result<Self> {
        // The files beside a database are beside the file that a link leads to.
        let path = &path.canonicalize()?;
        let look = || {
            let file = File::open(path)?;
            let written = file.metadata()?.modified().ok();
            let mut start = Vec::new();
            file.take(HEADER as u64).read_to_end(&mut start)?;
            Ok(Look { start, beside: Beside::read(path)?, written })
        };
        let (bytes, beside) = settled(look, || whole(path), |bytes| same(File::open(path)?, bytes))?;
        Self::new(bytes, &beside)
    }

    fn new(bytes: Vec<u8>, beside: &Beside) -> io::Result<Self> {
        let mut base = Self {
            pages: 0,
            size: 0,
            usable: 0,
            encoding: 1,
            over: HashMap::new(),
            bytes,
        };
        let mut kept = None;
        if let Some((size, pages)) = base.roll_back(&beside.journal)? {
            (base.size, kept) = (size, Some(pages));
        }
        let first = match base.over.get(&1) {
            Some(page) => page,
            None => &base.bytes,
        };
        if first.is_empty() {
            return Ok(base);
        }
        if first.len() < HEADER || !first.starts_with(MAGIC) {
            return Err(error("not a database"));
        }
        let size = match short(first, 16)? {
            1 => 65536,
            size if size.is_power_of_two() && size >= 512 => size,
            _ => return Err(damaged()),
        };
        if first[19] > 2 {
            return Err(error("the database has a newer format"));
        }
        if kept.is_some() && size != base.size {
            return Err(damaged());
        }
        let (logged, encoding) = (first[19] == 2, number(first, 56)?);
        base.usable = size - usize::from(first[20]);
        if base.usable < 480 {
            return Err(damaged());
        }
        (base.size, base.encoding) = (size, encoding);
        base.pages = kept.unwrap_or((base.bytes.len() / size) as u32);
        if logged {
            base.read_log(&beside.log)?;
        }
        // A page that nothing holds is damage where a tree names it.
        base.pages = base.pages.min((base.bytes.len() / size + base.over.len()) as u32);
        Ok(base)
    }

    /// Take the pages from a rollback journal. Give their size, and how many of them the
    /// database had.
    fn roll_back(&mut self, journal: &[u8]) -> io::Result<Option<(usize, u32)>> {
        const START: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
        let mut found = None;
        let mut rest = journal;
        while rest.len() >= 28 && rest.starts_with(&START) {
            let (count, nonce) = (number(rest, 8)?, number(rest, 12)?);
            let (sector, size) = (number(rest, 20)? as usize, number(rest, 24)? as usize);
            let pages = number(rest, 16)?;
            let (size, _) = *found.get_or_insert((size, pages));
            let powers = sector.is_power_of_two() && size.is_power_of_two();
            if !powers || !(32..=65536).contains(&sector) || !(512..=65536).contains(&size) {
                return Err(error("the journal of the database is damaged"));
            }
            let records = rest.get(sector..).unwrap_or_default().chunks_exact(size + 8);
            let mut read = 0;
            for record in records.take(count as usize) {
                let (page, data) = (number(record, 0)?, &record[4..size + 4]);
                let sum = data[size % 200..].iter().step_by(200).fold(nonce, |sum, &b| sum.wrapping_add(b.into()));
                // What follows was not written whole, so its page is still as it was.
                if page == 0 || sum != number(record, size + 4)? {
                    return Ok(found);
                }
                self.over.entry(page).or_insert_with(|| data.to_vec());
                read += 1;
            }
            if read == 0 {
                break;
            }
            let end = (sector + read * (size + 8)).next_multiple_of(sector);
            rest = rest.get(end..).unwrap_or_default();
        }
        Ok(found)
    }

    /// Take the pages of the transactions that a write-ahead log has whole.
    fn read_log(&mut self, log: &[u8]) -> io::Result<()> {
        if log.len() < 32 || !matches!(number(log, 0)?, 0x377f_0682 | 0x377f_0683) {
            return Ok(());
        }
        let word = if log[3] & 1 == 1 { u32::from_be_bytes } else { u32::from_le_bytes };
        let mut sums = [0_u32; 2];
        let mut add = |bytes: &[u8]| {
            for pair in bytes.chunks_exact(8) {
                let half = |at| word([pair[at], pair[at + 1], pair[at + 2], pair[at + 3]]);
                sums[0] = sums[0].wrapping_add(half(0)).wrapping_add(sums[1]);
                sums[1] = sums[1].wrapping_add(half(4)).wrapping_add(sums[0]);
            }
            sums
        };
        // A header that was not written whole has no transaction after it.
        if add(&log[..24]) != [number(log, 24)?, number(log, 28)?] {
            return Ok(());
        }
        if number(log, 4)? != 3_007_000 || number(log, 8)? as usize != self.size {
            return Err(error("the write-ahead log of the database is damaged"));
        }
        let mut open = Vec::new();
        for frame in log[32..].chunks_exact(24 + self.size) {
            let (head, data) = frame.split_at(24);
            if head[8..16] != log[16..24] {
                break;
            }
            add(&head[..8]);
            if add(data) != [number(head, 16)?, number(head, 20)?] {
                break;
            }
            open.push((number(head, 0)?, data));
            let pages = number(head, 4)?;
            if pages > 0 {
                self.pages = pages;
                self.over.extend(open.drain(..).map(|(page, data)| (page, data.to_vec())));
            }
        }
        if let Some(first) = self.over.get(&1) {
            self.encoding = number(first, 56)?;
        }
        Ok(())
    }

    fn page(&self, page: u32) -> io::Result<&[u8]> {
        if page == 0 || page > self.pages {
            return Err(damaged());
        }
        if let Some(data) = self.over.get(&page) {
            return Ok(&data[..self.usable]);
        }
        let start = (page as usize - 1) * self.size;
        self.bytes.get(start..start + self.usable).ok_or_else(damaged)
    }

    /// Give each row of a table, in the order of their numbers, with the values of the
    /// named columns. A column that the table does not have is Null. False means that there
    /// is no such table.
    pub fn rows(
        &self,
        table: &str,
        columns: &[&str],
        mut each: impl FnMut(Vec<Value>) -> io::Result<()>,
    ) -> io::Result<bool> {
        if self.pages == 0 {
            return Ok(false);
        }
        let mut found = None;
        self.walk(1, |_, record| {
            // Its columns are type, name, tbl_name, rootpage, and sql.
            let mut row = self.record(record, 5)?.into_iter();
            let mut next = || row.next().unwrap_or(Value::Null);
            let (kind, name, _, root, sql) = (next(), next(), next(), next(), next());
            if kind.into_text() == b"table" && name.into_text().eq_ignore_ascii_case(table.as_bytes()) {
                let root = root.integer().and_then(|n| u32::try_from(n).ok()).ok_or_else(damaged)?;
                found = Some((root, sql.into_text()));
            }
            Ok(())
        })?;
        let Some((root, sql)) = found else {
            return Ok(false);
        };
        let layout = schema::columns(&String::from_utf8_lossy(&sql))
            .ok_or_else(|| error("the database has a table of a form that is not known"))?;
        let places: Vec<_> = columns
            .iter()
            .map(|name| layout.names.iter().position(|(column, _)| column.eq_ignore_ascii_case(name)))
            .collect();
        self.walk(root, |id, record| {
            let values = self.record(record, layout.names.len())?;
            let value = |place: &Option<usize>| match place {
                Some(at) if Some(*at) == layout.id => Value::Integer(id),
                Some(at) => values.get(*at).cloned().unwrap_or(Value::Null),
                None => Value::Null,
            };
            each(places.iter().map(value).collect())
        })?;
        Ok(true)
    }

    /// Give the number and the record of each row in the tree of a table.
    fn walk(&self, root: u32, mut each: impl FnMut(i64, &[u8]) -> io::Result<()>) -> io::Result<()> {
        let mut used = vec![false; self.pages as usize + 1];
        let mut take = |page: u32| {
            let used = used.get_mut(page as usize).ok_or_else(damaged)?;
            if page == 0 || std::mem::replace(used, true) {
                return Err(damaged());
            }
            Ok(page)
        };
        let mut waiting = vec![take(root)?];
        while let Some(number_of_page) = waiting.pop() {
            let page = self.page(number_of_page)?;
            let at = if number_of_page == 1 { HEADER } else { 0 };
            let kind = page[at];
            let cells = short(page, at + 3)?;
            let start = match kind {
                5 => at + 12,
                13 => at + 8,
                _ => return Err(damaged()),
            };
            let pointers = page.get(start..start + 2 * cells).ok_or_else(damaged)?;
            let cell = |i: usize| page.get(short(pointers, 2 * i)?..).ok_or_else(damaged);
            if kind == 5 {
                waiting.push(take(number(page, at + 8)?)?);
                for i in (0..cells).rev() {
                    waiting.push(take(number(cell(i)?, 0)?)?);
                }
                continue;
            }
            let mut held = 0;
            for i in 0..cells {
                let (size, rest) = varint(cell(i)?)?;
                let (id, rest) = varint(rest)?;
                let size = usize::try_from(size).map_err(|_| damaged())?;
                let here = self.here(size);
                let local = rest.get(..here).ok_or_else(damaged)?;
                held += here;
                if held > self.usable {
                    return Err(damaged());
                }
                let mut record = Cow::from(local);
                if here < size {
                    let mut next = number(rest, here)?;
                    while record.len() < size {
                        let page = self.page(take(next)?)?;
                        next = number(page, 0)?;
                        let part = (size - record.len()).min(self.usable - 4);
                        record.to_mut().extend_from_slice(&page[4..4 + part]);
                    }
                }
                each(id as i64, &record)?;
            }
        }
        Ok(())
    }

    /// How much of a record of this size is in its cell. The rest is in pages of its own.
    fn here(&self, size: usize) -> usize {
        let most = self.usable - 35;
        if size <= most {
            return size;
        }
        let least = (self.usable - 12) * 32 / 255 - 23;
        let part = least + (size - least) % (self.usable - 4);
        if part <= most { part } else { least }
    }

    /// The first values of a record.
    fn record(&self, record: &[u8], most: usize) -> io::Result<Vec<Value>> {
        let (head, after) = varint(record)?;
        let split = usize::try_from(head).ok().filter(|&head| head <= record.len()).ok_or_else(damaged)?;
        let mut types = record.get(record.len() - after.len()..split).ok_or_else(damaged)?;
        let mut body = &record[split..];
        let mut values = Vec::new();
        while !types.is_empty() && values.len() < most {
            let kind;
            (kind, types) = varint(types)?;
            let size = match kind {
                0 | 8 | 9 => 0,
                1..=4 => kind as usize,
                5 => 6,
                6 | 7 => 8,
                12.. => usize::try_from((kind - 12) / 2).map_err(|_| damaged())?,
                _ => return Err(damaged()),
            };
            let (data, rest) = body.split_at_checked(size).ok_or_else(damaged)?;
            body = rest;
            let integer = || {
                let sign = if data[0] > 127 { -1 } else { 0 };
                data.iter().fold(sign, |n: i64, &b| n << 8 | i64::from(b))
            };
            values.push(match kind {
                0 => Value::Null,
                1..=6 => Value::Integer(integer()),
                7 => Value::Real(f64::from_bits(integer() as u64)),
                8 | 9 => Value::Integer(kind as i64 - 8),
                _ if kind % 2 == 0 => Value::Blob(data.to_vec()),
                _ => Value::Text(self.text(data)?),
            });
        }
        Ok(values)
    }

    fn text(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        let unit = match self.encoding {
            1 => return Ok(data.to_vec()),
            2 => u16::from_le_bytes,
            3 => u16::from_be_bytes,
            _ => return Err(damaged()),
        };
        let units = data.chunks_exact(2).map(|pair| unit([pair[0], pair[1]]));
        Ok(char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect::<String>().into_bytes())
    }
}
