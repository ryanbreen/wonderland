//! UEFI 2.10 chapter 5. Classic four-slot MBR and mirrored GPT with
//! as many entries as its header says. A sector has as many bytes as the disk says.
//! The logical partitions of an MBR follow the four primary ones, each with a
//! boot record of its own.
#![forbid(unsafe_code)]
mod dos;
pub use dos::ANOTHER;
mod gpt;
pub use gpt::CROWDED;
pub mod list;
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
    /// Whether this DOS partition holds logical ones.
    pub fn extended(&self) -> bool {
        matches!(self.kind.as_str(), "5" | "f" | "85")
    }
    /// The last sector, or the first one of a partition without any.
    pub fn last(&self) -> usize {
        self.start + self.size.saturating_sub(1)
    }
}
pub struct Table {
    /// What `grain` tells.
    grain: usize,
    /// The bytes of a sector.
    pub sector: usize,
    pub sectors: usize,
    pub gpt: bool,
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
}
impl Table {
    /// A new table for a disk with this many sectors of SECTOR bytes.
    pub fn new(sectors: usize, gpt: bool, sector: usize) -> Result<Self> {
        let mut table = Self::empty(sectors, gpt, sector)?;
        let id = random()?;
        table.id = if gpt {
            id.to_string().to_ascii_uppercase()
        } else {
            format!("0x{:08x}", long(&id.0, 0))
        };
        Ok(table)
    }
    fn empty(sectors: usize, gpt: bool, sector: usize) -> Result<Self> {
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
            gpt,
            id: String::new(),
            first: match gpt {
                true if large => grain,
                true => 2 + width,
                false => 1,
            },
            last: sectors - if gpt { 2 + width } else { 1 },
            slots: vec![None; if gpt { 128 } else { 4 }],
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
        match self.gpt || self.sectors <= 4 * usual {
            true => self.first,
            false => self.first.max(usual),
        }
    }
    /// Align new partitions to this many sectors.
    pub fn align(&mut self, sectors: usize) {
        self.grain = sectors.max(1)
    }
    /// Take a disk identifier: a GUID, or 32 bits in hexadecimal after 0x and
    /// in decimal otherwise.
    pub fn set_id(&mut self, id: &str) -> Result<()> {
        self.id = if self.gpt {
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
        if self.gpt {
            "gpt"
        } else {
            "dos"
        }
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
        self.slots = vec![None; if self.gpt { self.slots.len() } else { 4 }];
        self.records.clear();
        self.odd = false;
    }
    /// The first sector that the table leaves free.
    pub fn low(&self) -> usize {
        if self.gpt {
            2 + self.width()
        } else {
            1
        }
    }
    /// The last one.
    pub fn high(&self) -> usize {
        if self.gpt {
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
            if self.gpt {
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
            if self.gpt {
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
            self.parts().filter(|_| self.gpt).map(|(_, p)| ((p.start, p.size), p.uuid.0)).unzip();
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
    /// The table of a disk whose sectors have this many bytes, whatever the disk says.
    pub fn load_as(f: &mut File, sector: usize) -> Result<Option<Self>> {
        let sectors = bu_probe::size(f)? as usize / sector;
        // One sector has no room for a partition after the table.
        if sectors < 2 {
            return Ok(None);
        }
        let m = read(f, 0, 512)?;
        let h = read(f, sector, 512)?;
        let protective = m[446..510].chunks_exact(16).any(|e| e[4] == 0xee);
        // Without its signature an MBR shows nothing, a GPT behind it included.
        if m[510..] != [85, 170] {
            return Ok(None);
        }
        let cut = protective && gpt::is_cut(f, sectors, sector)?;
        if protective && !cut && gpt::is_there(f, &h, sectors, sector)? {
            return gpt::load(f, &m, sectors, sector).map(Some);
        }
        let mut t = Self::empty(sectors, false, sector)?;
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
        let span = |(i, p): (usize, &Partition)| {
            // Of an extended partition, the kernel only has the first 1024 bytes, or one
            // larger sector.
            let size = match !self.gpt && i <= 4 && p.extended() {
                true => p.size.min(1024_usize.div_ceil(self.sector)),
                false => p.size,
            };
            (i as u32, [p.start, size].map(|n| (n * self.sector) as u64))
        };
        bu_probe::update(f, &self.parts().map(span).collect::<Vec<_>>())
    }
    pub fn save(&self, f: &mut File) -> Result<()> {
        self.check(f)?;
        let n = self.sectors;
        let mut m = read(f, 0, 512)?;
        m[440..].fill(0);
        m[510..].copy_from_slice(&[85, 170]);
        if self.gpt {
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
            for at in [n - 1, 1] {
                let at = at * self.sector;
                if !self.loaded && !self.spare && read(f, at, 8)? == b"EFI PART" {
                    write(f, at, &[0; 8])?
                }
            }
        }
        write(f, 0, &m)?;
        f.sync_all()
    }
}
