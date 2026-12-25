//! A volume that is there already: its boot sector (FAT specification,
//! section 3), its allocation table (section 4), and what is to be written.
//! A change stays in memory until `flush`, which writes new clusters first,
//! then the tables, and then what names them.
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::File,
    io::{self, Error, Result, Write},
    os::unix::fs::FileExt,
};

/// The unit of the changes in memory. No sector of a volume is smaller.
const BLOCK: u64 = 512;
/// The unit in which the tables are read and written.
const PART: usize = 1 << 16;
/// Clusters from which a volume no longer has entries of 12 bits.
const FEWEST_16: u32 = 4085;
/// And from which it has entries of 32 bits.
const FEWEST_32: u32 = 65525;
/// Where FAT32 says that only one table is in use, and which.
const EXT_FLAGS: usize = 40;

/// A failure with the line and the status that a command ends with.
#[derive(Debug)]
pub struct Fail(pub u8, pub String);
impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for Fail {}
pub fn fail(status: u8, line: impl Into<String>) -> Error {
    Error::other(Fail(status, line.into()))
}

/// The bytes of a disk or of an image.
pub trait Storage {
    /// Read until the buffer is full or the disk ends.
    fn read(&self, pos: u64, buf: &mut [u8]) -> Result<usize>;
    fn write(&mut self, pos: u64, bytes: &[u8]) -> Result<()>;
    fn sync(&mut self) -> Result<()>;
    /// Refuse a write if something else uses the disk by now.
    fn claim(&self) -> Result<()> {
        Ok(())
    }
}
impl Storage for File {
    fn read(&self, pos: u64, buf: &mut [u8]) -> Result<usize> {
        let mut done = 0;
        while done < buf.len() {
            match self.read_at(&mut buf[done..], pos + done as u64) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }
    fn write(&mut self, pos: u64, bytes: &[u8]) -> Result<()> {
        self.write_all_at(bytes, pos)
    }
    fn sync(&mut self) -> Result<()> {
        match self.sync_all() {
            // A target that has nothing to wait for.
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
            done => done,
        }
    }
    fn claim(&self) -> Result<()> {
        match bu_probe::image_in_use(self)? {
            Some(how) => Err(fail(
                6,
                format!("The image {}, so nothing more is written.", how.text()),
            )),
            None => Ok(()),
        }
    }
}

pub fn word(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes([b[p], b[p + 1]])
}
pub fn long(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]])
}

/// The bits of an entry of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Twelve,
    Sixteen,
    /// Entries of 32 bits, of which the upper 4 are not part of the number.
    ThirtyTwo,
}
impl Width {
    pub fn bits(self) -> u32 {
        match self {
            Self::Twelve => 12,
            Self::Sixteen => 16,
            Self::ThirtyTwo => 32,
        }
    }
    /// The largest number that an entry holds.
    fn full(self) -> u32 {
        match self {
            Self::Twelve => 0xfff,
            Self::Sixteen => 0xffff,
            Self::ThirtyTwo => 0x0fff_ffff,
        }
    }
}

/// The kind of volume that a command expects.
#[derive(Clone, Copy)]
pub enum Variant {
    Standard,
    /// That of GEMDOS, with the width of the entries if it was given.
    Atari(Option<Width>),
}

/// What an entry of the table says of its cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Free,
    Bad,
    End,
    Next(u32),
    /// A cluster that the volume does not have.
    Outside(u32),
}

/// The values of a table with entries of one width, for the variant in use.
#[derive(Clone, Copy)]
pub struct Values {
    width: Width,
    atari: bool,
    /// The number of the last cluster.
    last: u32,
}
impl Values {
    fn read(&self, table: &[u8], n: u32) -> u32 {
        let n = n as usize;
        match self.width {
            Width::Twelve => u32::from(word(table, n + n / 2) >> (4 * (n % 2)) & 0xfff),
            Width::Sixteen => u32::from(word(table, n * 2)),
            Width::ThirtyTwo => long(table, n * 4) & 0x0fff_ffff,
        }
    }
    fn link(&self, value: u32) -> Link {
        let full = self.width.full();
        match value {
            0 => Link::Free,
            n if n >= full - 7 => Link::End,
            n if (2..=self.last).contains(&n) => Link::Next(n),
            n if n == full - 8 => Link::Bad,
            // GEMDOS calls all of the last sixteen bad that are no end and no cluster.
            n if self.atari && n >= full - 15 => Link::Bad,
            n => Link::Outside(n),
        }
    }
    fn value(&self, link: Link) -> u32 {
        match link {
            Link::Free => 0,
            Link::Bad => self.width.full() - 8,
            Link::End if self.atari => self.width.full(),
            Link::End => self.width.full() - 7,
            Link::Next(n) | Link::Outside(n) => n,
        }
    }
    fn write(&self, table: &mut [u8], n: u32, value: u32) {
        let at = n as usize * self.width.bits() as usize / 8;
        match self.width {
            Width::Twelve => {
                let shift = 4 * (n % 2);
                let kept = word(table, at) & !(0xfff << shift);
                super::put(table, at, usize::from(kept) | (value as usize) << shift);
            }
            Width::Sixteen => super::put(table, at, value as usize),
            Width::ThirtyTwo => {
                let kept = long(table, at) & 0xf000_0000;
                super::put32(table, at, (kept | value) as usize);
            }
        }
    }
    /// The bytes of a table up to the end of its last entry.
    fn bytes(&self) -> usize {
        ((self.last as usize + 1) * self.width.bits() as usize).div_ceil(8)
    }
}

/// Where the bytes of a cluster come from that a repair gives out.
#[derive(Clone, Copy, Debug)]
pub enum Source {
    Zeros,
    Cluster(u32),
}

pub struct Volume {
    storage: Box<dyn Storage>,
    /// Blocks that differ from the disk.
    changes: BTreeMap<u64, [u8; BLOCK as usize]>,
    /// Clusters to be filled before anything names them.
    copies: Vec<(Source, u32)>,
    /// Parts of the table that differ from the disk.
    parts: BTreeSet<usize>,
    /// The second entry of the table without the mark of a volume that is in use.
    /// It is written last.
    closed: Option<u32>,
    pub boot: [u8; 512],
    pub values: Values,
    pub width: Width,
    /// The other width that the entries may have, if the boot sector does not tell.
    pub other_width: Option<Width>,
    /// Bytes of a logical sector, and of a cluster.
    pub sector: u32,
    pub cluster: u32,
    pub reserved: u32,
    /// The number of tables, and the sectors of each.
    pub tables: u32,
    pub table_sectors: u32,
    /// The only table in use, if the volume does not keep them the same.
    pub only: Option<u32>,
    pub sectors: u32,
    pub root_entries: u32,
    /// The bytes in front of the root directory of FAT12 and FAT16, and of the clusters.
    pub root: u64,
    pub data: u64,
    /// The number of clusters.
    pub count: u32,
    /// The table in use, up to its last entry.
    table: Vec<u8>,
    /// The other table, where it differs.
    pub other: Option<Vec<u8>>,
    /// Clusters that only one table marked as bad, and that have a link in the other. The
    /// second one keeps the marks, because the kernel reads the first.
    marks: BTreeSet<u32>,
}

impl Volume {
    /// Read what the boot sector says, and refuse what no volume can be.
    pub fn open(storage: Box<dyn Storage>, variant: Variant) -> Result<Self> {
        let mut boot = [0; 512];
        exact(&*storage, 0, &mut boot)?;
        let no = |line: &str| Err(fail(1, line));
        let sector = u32::from(word(&boot, 11));
        let per_cluster = u32::from(boot[13]);
        let tables = u32::from(boot[16]);
        let root_entries = u32::from(word(&boot, 17));
        let sectors = match word(&boot, 19) {
            0 => long(&boot, 32),
            n => u32::from(n),
        };
        if sector == 0 {
            return no("Logical sector size is zero.");
        }
        if sector % BLOCK as u32 != 0 || !sector.is_power_of_two() {
            return Err(fail(
                1,
                format!(
                    "Logical sector size ({sector} bytes) is not a multiple of the physical \
                     sector size."
                ),
            ));
        }
        if per_cluster == 0 {
            return no("Cluster size is zero.");
        }
        if !per_cluster.is_power_of_two() {
            return Err(fail(
                1,
                format!("Cluster size ({per_cluster} sectors) is not a power of two."),
            ));
        }
        if !matches!(tables, 1 | 2) {
            return Err(fail(
                1,
                format!("Currently, only 1 or 2 FATs are supported, not {tables}."),
            ));
        }
        let is_wide = word(&boot, 22) == 0 && long(&boot, 36) != 0;
        let table_sectors = match word(&boot, 22) {
            0 => long(&boot, 36),
            n => u32::from(n),
        };
        let reserved = u32::from(word(&boot, 14));
        if reserved == 0 {
            return no("There is no reserved sector for the boot sector.");
        }
        let end = sectors.wrapping_sub(1);
        let mut last = [0];
        if storage.read(u64::from(end) * u64::from(sector), &mut last)? == 0 {
            return Err(fail(1, format!("Failed to read sector {end}.")));
        }
        if table_sectors == 0 {
            return no("FAT size is zero.");
        }
        let root = (u64::from(reserved) + u64::from(tables) * u64::from(table_sectors))
            * u64::from(sector);
        let data = root + u64::from(root_entries) * 32;
        if is_wide && root_entries != 0 {
            // The kernel would count the clusters from behind it. If the number is
            // damage, that is the text of other files.
            return Err(fail(
                1,
                format!(
                    "Root directory of {root_entries} entries in front of the clusters, which \
                     FAT32 does not have.\nThe clusters may not be where the boot sector says."
                ),
            ));
        }
        if !is_wide && root_entries == 0 {
            return no("Root directory has zero size.");
        }
        if !data.is_multiple_of(u64::from(sector)) {
            return Err(fail(
                1,
                format!(
                    "Root directory ({root_entries} entries) doesn't span an integral number of \
                     sectors."
                ),
            ));
        }
        let cluster = sector * per_cluster;
        let space = (u64::from(sectors) * u64::from(sector)).saturating_sub(data);
        let count = (space / u64::from(cluster)) as u32;
        if count == 0 {
            return no("Filesystem has no space for any data clusters");
        }
        let last = count + 1;
        let entries = |width: Width| {
            u64::from(table_sectors) * u64::from(sector) * 8 / u64::from(width.bits())
        };
        let fits =
            |width: &Width| u64::from(count) + 2 <= entries(*width) && last < width.full() - 8;
        // GEMDOS has entries of 12 bits on these floppies, and where the table has no
        // room for others. mkfs.fat can make both.
        let is_floppy = matches!(sectors, 720 | 1440 | 2880)
            || (u64::from(count) + 2) * 2 > u64::from(table_sectors) * u64::from(sector);
        let widths = match variant {
            _ if is_wide => vec![Width::ThirtyTwo],
            Variant::Atari(Some(width)) => vec![width],
            Variant::Atari(None) if is_floppy => vec![Width::Twelve, Width::Sixteen],
            Variant::Atari(None) => vec![Width::Sixteen, Width::Twelve],
            Variant::Standard if count < FEWEST_16 => vec![Width::Twelve],
            Variant::Standard => vec![Width::Sixteen],
        };
        let mut fitting = widths.iter().copied().filter(fits);
        let Some(width) = fitting.next() else {
            return Err(fail(
                1,
                format!(
                    "Filesystem has {count} clusters but only space for {} FAT entries.",
                    entries(widths[0]).saturating_sub(2)
                ),
            ));
        };
        let other_width = fitting.next();
        let atari = matches!(variant, Variant::Atari(_));
        Ok(Self {
            storage,
            changes: BTreeMap::new(),
            copies: Vec::new(),
            parts: BTreeSet::new(),
            closed: None,
            boot,
            values: Values { width, atari, last },
            width,
            other_width,
            sector,
            cluster,
            reserved,
            tables,
            table_sectors,
            only: Some(u32::from(boot[EXT_FLAGS] & 15))
                .filter(|&n| is_wide && boot[EXT_FLAGS] & 0x80 != 0 && tables > 1 && n < tables),
            sectors,
            root_entries,
            root,
            data,
            count,
            table: Vec::new(),
            other: None,
            marks: BTreeSet::new(),
        })
    }

    /// Read the tables with entries of this width.
    pub fn set_width(&mut self, width: Width) {
        self.width = width;
        self.values.width = width;
    }
    /// The cluster where the root directory begins, or 0 where it has its own place.
    pub fn root_cluster(&self) -> u32 {
        match self.width {
            Width::ThirtyTwo => long(&self.boot, 44) & 0x0fff_ffff,
            _ => 0,
        }
    }
    pub fn has(&self, cluster: u32) -> bool {
        (2..=self.values.last).contains(&cluster)
    }
    /// The place of the fields that the boot sector has since DOS 4.
    pub fn extension(&self) -> usize {
        match self.width {
            Width::ThirtyTwo => 64,
            _ => 36,
        }
    }
    /// Whether the boot sector has a volume ID and a label.
    pub fn has_label(&self) -> bool {
        self.boot[self.extension() + 2] == 0x29
    }
    pub fn place(&self, cluster: u32) -> u64 {
        self.data + u64::from(cluster - 2) * u64::from(self.cluster)
    }
    /// The cluster that has this byte, if one does.
    pub fn cluster_at(&self, pos: u64) -> Option<u32> {
        let from = pos.checked_sub(self.data)?;
        Some((from / u64::from(self.cluster)) as u32 + 2)
    }
    pub fn table_place(&self, table: u32) -> u64 {
        (u64::from(self.reserved) + u64::from(table) * u64::from(self.table_sectors))
            * u64::from(self.sector)
    }

    /// Some systems go by the number of clusters alone.
    pub fn warn_few_clusters(&self) {
        if self.width == Width::ThirtyTwo && self.count < FEWEST_32 {
            eprintln!(
                "Warning: Filesystem is FAT32 according to fat_length and fat32_length fields,\n  \
                 but has only {} clusters, less than the required minimum of {FEWEST_32}.\n  \
                 This may lead to problems on some systems.",
                self.count
            );
        }
    }

    /// Read bytes as they will be after the repair.
    pub fn read(&self, pos: u64, len: usize) -> Result<Vec<u8>> {
        let mut bytes = vec![0; len];
        exact(&*self.storage, pos, &mut bytes)?;
        let end = pos + len as u64;
        for (&block, new) in self.changes.range(pos / BLOCK..end.div_ceil(BLOCK)) {
            let start = block * BLOCK;
            let (from, to) = (start.max(pos), (start + BLOCK).min(end));
            bytes[(from - pos) as usize..(to - pos) as usize]
                .copy_from_slice(&new[(from - start) as usize..(to - start) as usize]);
        }
        Ok(bytes)
    }
    pub fn write(&mut self, pos: u64, bytes: &[u8]) -> Result<()> {
        let mut done = 0;
        while done < bytes.len() {
            let at = pos + done as u64;
            let (block, from) = (at / BLOCK, (at % BLOCK) as usize);
            let len = (BLOCK as usize - from).min(bytes.len() - done);
            let mut whole = [0; BLOCK as usize];
            if let Some(changed) = self.changes.get(&block) {
                whole = *changed;
            } else if len < whole.len() {
                exact(&*self.storage, block * BLOCK, &mut whole)?;
            }
            whole[from..from + len].copy_from_slice(&bytes[done..done + len]);
            self.changes.insert(block, whole);
            done += len;
        }
        Ok(())
    }
    /// Change bytes of the boot sector.
    pub fn set_boot(&mut self, pos: usize, bytes: &[u8]) -> Result<()> {
        self.boot[pos..pos + bytes.len()].copy_from_slice(bytes);
        self.write(pos as u64, bytes)
    }
    /// Whether the disk gives out a cluster.
    pub fn is_readable(&self, cluster: u32) -> bool {
        let mut bytes = vec![0; self.cluster as usize];
        matches!(self.storage.read(self.place(cluster), &mut bytes), Ok(n) if n == bytes.len())
    }

    /// The table with this number, from the disk.
    pub fn load(&self, table: u32) -> Result<Vec<u8>> {
        let mut bytes = vec![0; self.values.bytes().next_multiple_of(4)];
        let length = self.values.bytes();
        let start = self.table_place(table);
        for (i, part) in bytes[..length].chunks_mut(PART).enumerate() {
            exact(&*self.storage, start + (i * PART) as u64, part)?;
        }
        Ok(bytes)
    }
    /// Use a table. With `resync`, every table on the disk is written from it.
    pub fn use_table(&mut self, table: Vec<u8>, resync: bool) {
        self.table = table;
        if resync {
            self.resync();
        }
    }
    pub fn resync(&mut self) {
        self.parts = (0..self.values.bytes().div_ceil(PART)).collect();
    }
    pub fn swap_tables(&mut self) {
        if let Some(other) = &mut self.other {
            std::mem::swap(other, &mut self.table);
        }
    }
    /// Mark a cluster as bad in the second table, whatever the first one says.
    pub fn keep_mark(&mut self, n: u32) {
        self.marks.insert(n);
    }
    pub fn raw(&self, n: u32) -> u32 {
        self.values.read(&self.table, n)
    }
    pub fn link(&self, n: u32) -> Link {
        self.values.link(self.raw(n))
    }
    /// What the other table says of a cluster, where the two differ.
    pub fn other_link(&self, n: u32) -> Option<Link> {
        let value = self.values.read(self.other.as_ref()?, n);
        (value != self.raw(n)).then(|| self.values.link(value))
    }
    pub fn link_in_other(&self, n: u32) -> Option<Link> {
        let other = self.other.as_ref()?;
        Some(self.values.link(self.values.read(other, n)))
    }
    /// Whether the first entry is what every table begins with: all bits but
    /// those of the medium.
    pub fn is_table_begun(&self) -> bool {
        self.raw(0) >= self.width.full() - 15
    }
    pub fn begin_table(&mut self) {
        self.set_raw(0, self.width.full() - 0xff + u32::from(self.boot[21]));
    }
    /// The entry of a table on the disk, for a command that needs only a few.
    pub fn link_on_disk(&self, table: u32, n: u32) -> Result<Link> {
        let first = n as usize * self.width.bits() as usize / 8;
        let mut bytes = [0; 4];
        let len = if self.width == Width::ThirtyTwo { 4 } else { 2 };
        exact(
            &*self.storage,
            self.table_place(table) + first as u64,
            &mut bytes[..len],
        )?;
        let value = match self.width {
            Width::Twelve => u32::from(word(&bytes, 0) >> (4 * (n % 2)) & 0xfff),
            Width::Sixteen => u32::from(word(&bytes, 0)),
            Width::ThirtyTwo => long(&bytes, 0) & 0x0fff_ffff,
        };
        Ok(self.values.link(value))
    }
    pub fn set(&mut self, n: u32, link: Link) {
        self.set_raw(n, self.values.value(link));
    }
    pub fn set_raw(&mut self, n: u32, value: u32) {
        let at = n as usize * self.width.bits() as usize / 8;
        self.values.write(&mut self.table, n, value);
        self.parts.insert(at / PART);
        if self.width == Width::Twelve {
            self.parts.insert((at + 1) / PART);
        }
    }

    /// Fill a cluster with zeros or the bytes of another before anything names it.
    pub fn fill(&mut self, source: Source, cluster: u32) {
        self.copies.push((source, cluster));
    }
    /// Give a cluster of a directory its bytes now, so that they can be read and changed.
    pub fn fill_now(&mut self, bytes: &[u8], cluster: u32) -> Result<()> {
        self.write(self.place(cluster), bytes)
    }
    pub fn is_changed(&self) -> bool {
        !(self.changes.is_empty()
            && self.copies.is_empty()
            && self.parts.is_empty()
            && self.closed.is_none())
    }
    /// Take the mark of a volume that is in use from the table, after all other changes.
    pub fn close(&mut self, second: u32) {
        self.closed = Some(second);
    }
    fn write_tables(&mut self) -> Result<()> {
        let end = self.values.bytes();
        let mut others = Vec::new();
        if !self.marks.is_empty() {
            others.clone_from(&self.table);
            let bad = self.values.value(Link::Bad);
            for &n in &self.marks {
                self.values.write(&mut others, n, bad);
            }
        }
        for part in std::mem::take(&mut self.parts) {
            let range = part * PART..((part + 1) * PART).min(end);
            for table in 0..self.tables {
                let place = self.table_place(table) + range.start as u64;
                let bytes = match self.marks.is_empty() || table == 0 {
                    true => &self.table,
                    false => &others,
                };
                let written = self.storage.write(place, &bytes[range.clone()]);
                // One that is not in use may be so because it cannot be written.
                if self.only.is_none_or(|n| n == table) {
                    written?;
                }
            }
        }
        Ok(())
    }
    /// Write everything: what a table does not name yet, the tables, and the rest.
    /// The boot sector and the second entry of the table say whether the volume needs
    /// a check, so they come last.
    pub fn flush(&mut self) -> Result<()> {
        if !self.is_changed() {
            return Ok(());
        }
        self.storage.claim()?;
        if !self.copies.is_empty() {
            let mut bytes = vec![0; self.cluster as usize];
            for (source, to) in std::mem::take(&mut self.copies) {
                match source {
                    Source::Zeros => bytes.fill(0),
                    Source::Cluster(from) => {
                        exact(&*self.storage, self.place(from), &mut bytes)?;
                    }
                }
                let place = self.place(to);
                self.storage.write(place, &bytes)?;
            }
            self.storage.sync()?;
        }
        self.write_tables()?;
        let boot = self.changes.remove(&0);
        for (block, bytes) in std::mem::take(&mut self.changes) {
            self.storage.write(block * BLOCK, &bytes)?;
        }
        self.storage.sync()?;
        let closed = self.closed.take();
        if boot.is_none() && closed.is_none() {
            return Ok(());
        }
        if let Some(second) = closed {
            self.set_raw(1, second);
            self.write_tables()?;
        }
        if let Some(bytes) = boot {
            self.storage.write(0, &bytes)?;
        }
        self.storage.sync()
    }
}

fn exact(storage: &dyn Storage, pos: u64, buf: &mut [u8]) -> Result<()> {
    let len = buf.len();
    match storage.read(pos, buf) {
        Ok(n) if n == len => Ok(()),
        Ok(n) => Err(fail(1, format!("Got {n} bytes instead of {len} at {pos}"))),
        Err(e) => Err(fail(
            1,
            format!("Read {len} bytes at {pos}:{}", bu_diag::file_error(&e)),
        )),
    }
}

/// End a command: its status, or its last line.
pub fn conclude(result: Result<u8>, out: &mut impl Write, name: Option<&str>) -> u8 {
    let result = result.and_then(|status| out.flush().map(|()| status));
    let error = match result {
        Ok(status) => return status,
        Err(e) => e,
    };
    let _ = out.flush();
    let (status, line) = match error.get_ref().and_then(|e| e.downcast_ref::<Fail>()) {
        Some(Fail(status, line)) => (*status, line.clone()),
        None => (1, bu_diag::file_error(&error)),
    };
    if !line.is_empty() {
        let prefix = name.map(|n| format!("{n}: ")).unwrap_or_default();
        let _ = writeln!(io::stderr(), "{prefix}{line}");
    }
    status
}
