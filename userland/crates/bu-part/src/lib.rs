//! UEFI 2.10 chapter 5. Classic four-slot MBR and mirrored GPT with
//! as many entries as its header says. A sector has as many bytes as the disk says.
//! The logical partitions of an MBR follow the four primary ones, each with a
//! boot record of its own. `foreign` has the tables of other machines.
#![forbid(unsafe_code)]
mod dos;
pub use dos::ANOTHER;
pub mod foreign;
mod gpt;
pub use gpt::{CROWDED, DISPLACED};
pub mod list;
pub mod reader;
pub mod types;
pub mod units;
use bu_crc::crc32;
use bu_uuid::Uuid;
use std::{
    fs::File,
    io::{Error, Read, Result, Seek, SeekFrom, Write},
};
fn long(b: &[u8], p: usize) -> usize {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap()) as usize
}
fn put32(b: &mut [u8], p: usize, v: usize) {
    b[p..p + 4].copy_from_slice(&(v as u32).to_le_bytes())
}
fn write(f: &mut File, pos: usize, b: &[u8]) -> Result<()> {
    f.seek(SeekFrom::Start(pos as u64))?;
    f.write_all(b)
}
fn read(f: &mut File, pos: usize, n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0; n];
    f.seek(SeekFrom::Start(pos as u64))?;
    f.read_exact(&mut b)?;
    Ok(b)
}

fn quad(b: &[u8], p: usize) -> usize {
    u64::from_le_bytes(b[p..p + 8].try_into().unwrap()) as usize
}
fn set(b: &mut [u8], p: usize, v: usize) {
    b[p..p + 8].copy_from_slice(&(v as u64).to_le_bytes())
}
fn guid(b: &[u8]) -> Uuid {
    let mut id: [u8; 16] = b[..16].try_into().unwrap();
    id[..4].reverse();
    id[4..6].reverse();
    id[6..8].reverse();
    Uuid(id)
}
pub fn random() -> Result<Uuid> {
    let mut b = [0; 16];
    if bu_sys::random_bytes(&mut b)? != 16 {
        return Err(Error::other("short random read"));
    }
    Ok(Uuid::v4(b))
}
/// Whether sector AT has a GPT header that belongs there and is undamaged.
fn intact(f: &mut File, at: usize, sector: usize) -> Result<bool> {
    let mut h = read(f, at * sector, 512)?;
    let (size, check) = (long(&h, 12), long(&h, 16));
    put32(&mut h, 16, 0);
    Ok(&h[..8] == b"EFI PART"
        && (92..=512).contains(&size)
        && crc32(0, &h[..size]) as usize == check
        && quad(&h, 24) == at)
}
fn invalid() -> Error {
    Error::other("invalid or unsupported partition table")
}
/// The kinds of tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Dos,
    Gpt,
    /// The disk label of SunOS.
    Sun,
    /// The volume header of IRIX, which parted calls dvh.
    Sgi,
    /// The disk label of the BSDs.
    Bsd,
    /// The Apple partition map.
    Mac,
    /// The rigid disk block.
    Amiga,
    Atari,
    Pc98,
}
impl Scheme {
    /// All that are read here.
    pub const ALL: [Self; 9] = [
        Self::Dos,
        Self::Gpt,
        Self::Sun,
        Self::Sgi,
        Self::Bsd,
        Self::Mac,
        Self::Amiga,
        Self::Atari,
        Self::Pc98,
    ];
    /// Those that fdisk and sfdisk know.
    pub const USUAL: [Self; 5] = [Self::Dos, Self::Gpt, Self::Sun, Self::Sgi, Self::Bsd];

    pub fn name(self) -> &'static str {
        match self {
            Self::Dos => "dos",
            Self::Gpt => "gpt",
            Self::Sun => "sun",
            Self::Sgi => "sgi",
            Self::Bsd => "bsd",
            Self::Mac => "mac",
            Self::Amiga => "amiga",
            Self::Atari => "atari",
            Self::Pc98 => "pc98",
        }
    }
    /// The name that parted has for it.
    pub fn parted_name(self) -> &'static str {
        match self {
            Self::Dos => "msdos",
            Self::Sgi => "dvh",
            _ => self.name(),
        }
    }
    /// The one of fdisk and sfdisk with this name.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "mbr" => Some(Self::Dos),
            _ => Self::USUAL.into_iter().find(|kind| kind.name() == name),
        }
    }
}
#[derive(Clone)]
pub struct Partition {
    pub start: usize,
    pub size: usize,
    pub kind: String,
    pub boot: bool,
    pub uuid: Uuid,
    pub name: String,
    pub attributes: usize,
    /// Where a DOS entry on the disk puts the partition, and how it says so
    /// in cylinders, heads, and sectors.
    pub entry: Option<dos::Entry>,
}
impl Partition {
    /// Whether this partition of a DOS table holds logical ones.
    pub(crate) fn extended(&self) -> bool {
        matches!(self.kind.as_str(), "5" | "f" | "85")
    }
    /// The last sector, or the first one of a partition without any.
    pub fn last(&self) -> usize {
        self.start + self.size.saturating_sub(1)
    }
}
/// What a partition is to the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Primary,
    /// It holds the logical ones.
    Extended,
    Logical,
}
pub struct Table {
    /// What `grain` tells.
    grain: usize,
    /// The bytes of a sector.
    pub sector: usize,
    pub sectors: usize,
    pub scheme: Scheme,
    /// The identifier of a DOS table or a GPT. Others have none.
    pub id: String,
    pub first: usize,
    pub last: usize,
    /// On a DOS disk, the logical partitions follow the four primary ones.
    pub slots: Vec<Option<Partition>>,
    /// The sectors of the boot records of the logical partitions, in the same
    /// order. The first one is where the extended partition starts.
    pub records: Vec<usize>,
    /// The sectors of every boot record that was read, also of one that has only
    /// a link to the next.
    pub chain: Vec<usize>,
    /// What is odd about the table that was read.
    pub notes: Vec<String>,
    /// A new DOS table leaves a GPT where it is.
    pub spare: bool,
    /// The table is one that `load` read.
    loaded: bool,
    /// The boot records of the logical partitions hold something that a new
    /// chain of them would lose.
    odd: bool,
    /// The second copy of a GPT is not at the end of the disk, which has grown.
    pub displaced: bool,
    /// The protective entry in front of a GPT is marked as the one to boot from, which some
    /// firmware wants.
    pub pmbr_boot: bool,
    /// The heads of the disk, and the sectors of a track, by which the entries of a DOS table
    /// name cylinders, heads, and sectors.
    pub geometry: [usize; 2],
    /// Why this DOS table, which stands in front of a GPT, cannot be changed.
    hidden: Option<&'static str>,
    /// What a table has that is neither DOS nor GPT.
    pub own: foreign::Own,
}
impl Table {
    pub fn is_gpt(&self) -> bool {
        self.scheme == Scheme::Gpt
    }
    pub fn is_dos(&self) -> bool {
        self.scheme == Scheme::Dos
    }
    /// Whether P is the extended partition of a DOS table.
    pub fn is_outer(&self, p: &Partition) -> bool {
        self.is_dos() && p.extended()
    }
    /// What the partition in slot I is to the others. The files in the volume header of an SGI
    /// disk count as logical ones, once `show_files` has them.
    pub fn part(&self, i: usize) -> Part {
        let Some(Some(p)) = self.slots.get(i) else {
            return Part::Primary;
        };
        match self.scheme {
            _ if self.is_logical(i) => Part::Logical,
            Scheme::Dos if p.extended() => Part::Extended,
            Scheme::Sgi if i >= 16 => Part::Logical,
            Scheme::Sgi if p.kind == foreign::HEADER => Part::Extended,
            Scheme::Atari if p.attributes & foreign::LOGICAL != 0 => Part::Logical,
            _ => Part::Primary,
        }
    }
    /// A new table for a disk with this many sectors of SECTOR bytes.
    pub fn new(sectors: usize, scheme: Scheme, sector: usize) -> Result<Self> {
        Self::shaped(sectors, scheme, sector, foreign::GEOMETRY)
    }
    /// The same for a disk with this many heads, and sectors of a track, which a table that
    /// counts cylinders keeps.
    pub fn shaped(sectors: usize, scheme: Scheme, sector: usize, shape: [usize; 2]) -> Result<Self> {
        let mut table = Self::empty(sectors, scheme, sector)?;
        match scheme {
            Scheme::Dos => table.id = format!("0x{:08x}", long(&random()?.0, 0)),
            Scheme::Gpt => table.id = random()?.to_string().to_ascii_uppercase(),
            _ => table.shape_near(shape)?,
        }
        Ok(table)
    }
    fn empty(sectors: usize, scheme: Scheme, sector: usize) -> Result<Self> {
        let gpt = scheme == Scheme::Gpt;
        let width = gpt::width(128, sector);
        if sectors < if gpt { 2 * width + 4 } else { 2 } {
            return Err(invalid());
        }
        let large = sectors > (4 << 20) / sector;
        let grain = if large { (1 << 20) / sector } else { 1 };
        Ok(Self {
            sectors,
            sector,
            grain,
            scheme,
            id: String::new(),
            first: match gpt {
                true if large => grain,
                true => 2 + width,
                false => foreign::first(scheme),
            },
            last: sectors - if gpt { 2 + width } else { 1 },
            slots: vec![None; if gpt { 128 } else { foreign::slots(scheme) }],
            records: Vec::new(),
            chain: Vec::new(),
            notes: Vec::new(),
            spare: false,
            loaded: false,
            odd: false,
            displaced: false,
            pmbr_boot: false,
            geometry: dos::GEOMETRY,
            hidden: None,
            own: foreign::Own::default(),
        })
    }
    /// What partitions are aligned to, in sectors: 1 MiB, but one sector on a
    /// disk of at most 4 MiB.
    pub fn grain(&self) -> usize {
        self.grain
    }
    /// The first sector for a new partition. That of a DOS table begins behind 1 MiB,
    /// however closely the partitions are aligned.
    pub fn begin(&self) -> usize {
        let usual = (1 << 20) / self.sector;
        match self.scheme {
            Scheme::Dos | Scheme::Bsd if self.sectors > 4 * usual => self.first.max(usual),
            // Files can be there without a partition around them.
            Scheme::Sgi => foreign::HEADER_LENGTH,
            _ => self.first,
        }
    }
    /// Align new partitions to this many sectors.
    pub fn align(&mut self, sectors: usize) {
        self.grain = sectors.max(1)
    }
    /// Take a disk identifier: a GUID, or 32 bits in hexadecimal after 0x and
    /// in decimal otherwise.
    pub fn set_id(&mut self, id: &str) -> Result<()> {
        self.id = if !matches!(self.scheme, Scheme::Dos | Scheme::Gpt) {
            return Err(Error::other(format!("a {} table has no identifier", self.label())));
        } else if self.is_gpt() {
            let id = Uuid::parse(id.as_bytes()).ok_or_else(invalid)?;
            id.to_string().to_ascii_uppercase()
        } else {
            let number = match id.strip_prefix("0x").or_else(|| id.strip_prefix("0X")) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => id.parse(),
            };
            format!("0x{:08x}", number.map_err(|_| invalid())?)
        };
        Ok(())
    }
    pub fn label(&self) -> &'static str {
        self.scheme.name()
    }
    pub fn parts(&self) -> impl Iterator<Item = (usize, &Partition)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.as_ref().map(|p| (i + 1, p)))
    }
    /// The sectors that the entries of a GPT take.
    pub fn width(&self) -> usize {
        gpt::width(self.slots.len(), self.sector)
    }
    /// Refuse a protective table whose GPT cannot be read: its own entry is no partition.
    pub fn readable(&self) -> Result<()> {
        let protective = self.parts().any(|(_, p)| p.kind == "ee");
        match self.hidden.filter(|_| protective) {
            Some(why) => Err(Error::other(why)),
            None => Ok(()),
        }
    }
    /// Refuse to change a table whose logical partitions could not all be read,
    /// or one that stands in the way of a GPT.
    pub fn changeable(&self) -> Result<()> {
        if let Some(why) = self.hidden {
            return Err(Error::other(why));
        }
        if !self.odd {
            return Ok(());
        }
        Err(Error::other(
            "the boot records of the logical partitions are damaged; the table can only be shown or replaced, not changed",
        ))
    }
    /// Delete every partition.
    pub fn clear(&mut self) {
        self.slots = vec![None; if self.is_dos() { 4 } else { self.slots.len() }];
        self.records.clear();
        self.odd = false;
    }
    /// The first sector that the table leaves free.
    pub fn low(&self) -> usize {
        if self.is_gpt() {
            2 + self.width()
        } else {
            foreign::first(self.scheme)
        }
    }
    /// The last one.
    pub fn high(&self) -> usize {
        if self.is_gpt() {
            self.sectors.saturating_sub(self.low())
        } else {
            self.sectors - 1
        }
    }
    /// What `save` requires of a table.
    pub fn validate(&self) -> Result<()> {
        self.changeable()?;
        if self.first < self.low() || self.last > self.high() || self.last < self.first {
            return Err(invalid());
        }
        if !matches!(self.scheme, Scheme::Dos | Scheme::Gpt) {
            return self.validate_foreign();
        }
        let wrong = |i: usize, what: &str| Err(Error::other(format!("partition {i} {what}")));
        let clash = || Err(Error::other("overlapping partitions or duplicate UUID"));
        for (i, p) in self.parts() {
            if p.size == 0 {
                return wrong(i, "has no sectors");
            }
            if p.start < self.first {
                return wrong(i, "starts before the first sector that the table can use");
            }
            if p.start > self.last || p.size > self.last - p.start + 1 {
                return wrong(i, "ends after the last sector that the table can use");
            }
            if self.is_gpt() {
                if p.name.encode_utf16().count() > 36
                    || p.name.contains('\0')
                    || p.uuid.0 == [0; 16]
                    || Uuid::parse(p.kind.as_bytes()).is_none_or(|id| id.0 == [0; 16])
                {
                    return Err(invalid());
                }
            } else if p.start.max(p.size) > u32::MAX as usize
                || matches!(u8::from_str_radix(&p.kind, 16), Err(_) | Ok(0 | 0xee))
            {
                return Err(invalid());
            }
            if self.is_gpt() {
                continue;
            }
            for (j, q) in self.parts().take_while(|(j, _)| *j < i) {
                // A logical partition lies in the extended one.
                let inside = i > 4 && j <= 4 && q.extended();
                if p.extended() && q.extended()
                    || (!inside && q.start < p.start + p.size && p.start < q.start + q.size)
                {
                    return clash();
                }
            }
        }
        // A GPT can have so many that comparing each with each takes half a minute.
        let (mut places, mut ids): (Vec<_>, Vec<_>) =
            self.parts().filter(|_| self.is_gpt()).map(|(_, p)| ((p.start, p.size), p.uuid.0)).unzip();
        places.sort_unstable();
        ids.sort_unstable();
        if places.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0) || ids.windows(2).any(|w| w[0] == w[1]) {
            return clash();
        }
        dos::validate(self)
    }
    pub fn load(f: &mut File) -> Result<Option<Self>> {
        let sector = bu_probe::sector(f)? as usize;
        Self::load_as(f, sector)
    }
    /// The table of a disk whose sectors have this many bytes, whatever the disk says. It is
    /// one of those that fdisk and sfdisk know.
    pub fn load_as(f: &mut File, sector: usize) -> Result<Option<Self>> {
        Self::load_of(f, sector, &Scheme::USUAL)
    }
    /// The same of these kinds.
    pub fn load_of(f: &mut File, sector: usize, kinds: &[Scheme]) -> Result<Option<Self>> {
        let sectors = bu_probe::size(f)? as usize / sector;
        // One sector has no room for a partition after the table.
        if sectors < 2 {
            return Ok(None);
        }
        let m = read(f, 0, 512)?;
        let h = read(f, sector, 512)?;
        let protective = m[446..510].chunks_exact(16).any(|e| e[4] == 0xee);
        // The marks of the others say more than the two bytes at the end of an MBR, which can
        // also be the checksum of a Sun label.
        if let Some(scheme) = foreign::find(f, sector, sectors, kinds)? {
            return Self::load_foreign(f, scheme, sectors, sector).map(Some);
        }
        // Without its signature an MBR shows nothing, a GPT behind it included.
        if m[510..] != [85, 170] {
            return Ok(None);
        }
        let cut = protective && gpt::is_cut(f, sectors, sector)?;
        if protective && !cut && gpt::is_there(f, &h, sectors, sector)? {
            return gpt::load(f, &m, sectors, sector).map(Some);
        }
        let mut t = Self::empty(sectors, Scheme::Dos, sector)?;
        t.loaded = true;
        dos::load(f, &m, &mut t)?;
        // The protective entry with a damaged type, or without its entry. A DOS
        // table that took the place of a GPT has partitions elsewhere.
        if cut {
            t.hidden = Some("the disk ends before its GPT does; make it as long as it was, or replace the table");
            t.notes.push("The disk ends before its GPT does.".into());
        } else if t.parts().all(|(_, p)| p.start == 1)
            && (intact(f, 1, sector)? || intact(f, sectors - 1, sector)?)
        {
            t.hidden = Some("the disk has a GPT that its MBR does not show; the MBR can only be replaced by a new table, not changed");
            t.notes.push("The disk has a GPT that its MBR does not show.".into());
        }
        Ok(Some(t))
    }
    /// Whether this table was made here, and not read from a disk.
    pub fn is_new(&self) -> bool {
        !self.loaded
    }
    /// Whether `save` can write this table here, before anything is changed.
    pub fn check(&self, f: &mut File) -> Result<()> {
        self.validate()?;
        // Only a GPT can end before the disk does, with its second copy.
        let sectors = bu_probe::size(f)? as usize / self.sector;
        if self.sectors != sectors && !(self.displaced && self.sectors < sectors) {
            return Err(invalid());
        }
        dos::check(f, self)?;
        Ok(())
    }
    /// Give the kernel these partitions one by one, for a disk that it does not read
    /// again. What it refused comes back.
    pub fn inform(&self, f: &File) -> Result<Vec<bu_probe::Refused>> {
        bu_probe::update(f, &self.spans())
    }
    pub fn save(&self, f: &mut File) -> Result<()> {
        self.check(f)?;
        let n = self.sectors;
        let mut m = read(f, 0, 512)?;
        if !self.loaded && self.own.slice.is_none() {
            self.clear_foreign(f, &mut m)?;
        }
        if !matches!(self.scheme, Scheme::Dos | Scheme::Gpt) {
            self.save_foreign(f)?;
            if !self.loaded && !self.spare && self.own.slice.is_none() {
                self.clear_gpt(f)?;
            }
            return f.sync_all();
        }
        m[440..].fill(0);
        m[510..].copy_from_slice(&[85, 170]);
        if self.is_gpt() {
            let id = Uuid::parse(self.id.as_bytes()).ok_or_else(invalid)?;
            m[446..454].copy_from_slice(&[0, 0, 2, 0, 238, 255, 255, 255]);
            if self.pmbr_boot {
                m[446] = 128;
            }
            put32(&mut m, 454, 1);
            let disk = bu_probe::size(f)? as usize / self.sector;
            put32(&mut m, 458, (disk - 1).min(u32::MAX as usize));
            let (count, width) = (self.slots.len(), self.width());
            let mut a = vec![0; width * self.sector];
            for (i, p) in self.parts() {
                let e = &mut a[(i - 1) * 128..i * 128];
                e[..16].copy_from_slice(
                    &guid(&Uuid::parse(p.kind.as_bytes()).ok_or_else(invalid)?.0).0,
                );
                e[16..32].copy_from_slice(&guid(&p.uuid.0).0);
                set(e, 32, p.start);
                set(e, 40, p.start + p.size - 1);
                set(e, 48, p.attributes);
                for (b, v) in e[56..].chunks_exact_mut(2).zip(p.name.encode_utf16()) {
                    b.copy_from_slice(&v.to_le_bytes())
                }
            }
            for (here, other, pos) in [(n - 1, 1, n - 1 - width), (1, n - 1, 2)] {
                let mut h = vec![0; self.sector];
                h[..8].copy_from_slice(b"EFI PART");
                put32(&mut h, 8, 65536);
                put32(&mut h, 12, 92);
                set(&mut h, 24, here);
                set(&mut h, 32, other);
                set(&mut h, 40, self.first);
                set(&mut h, 48, self.last);
                h[56..72].copy_from_slice(&guid(&id.0).0);
                set(&mut h, 72, pos);
                put32(&mut h, 80, count);
                put32(&mut h, 84, 128);
                put32(&mut h, 88, crc32(0, &a[..count * 128]) as usize);
                let check = crc32(0, &h[..92]);
                put32(&mut h, 16, check as usize);
                write(f, pos * self.sector, &a)?;
                write(f, here * self.sector, &h)?;
                // One whole copy is on the disk before the other one changes.
                f.sync_all()?;
            }
        } else {
            let id =
                u32::from_str_radix(self.id.trim_start_matches("0x"), 16).map_err(|_| invalid())?;
            put32(&mut m, 440, id as usize);
            for (i, p) in self.parts().take_while(|(i, _)| *i <= 4) {
                m[446 + (i - 1) * 16..][..16].copy_from_slice(&dos::entry(p, 0, self.geometry)?);
            }
            dos::save(f, self)?;
            if !self.loaded && !self.spare {
                self.clear_gpt(f)?;
            }
        }
        write(f, 0, &m)?;
        f.sync_all()
    }
    /// Take the marks off the headers of a GPT that this new table replaces.
    fn clear_gpt(&self, f: &mut File) -> Result<()> {
        for at in [self.sectors - 1, 1] {
            let at = at * self.sector;
            if read(f, at, 8)? == b"EFI PART" {
                write(f, at, &[0; 8])?
            }
        }
        Ok(())
    }
}
