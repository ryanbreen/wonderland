//! UEFI 2.10 chapter 5. Classic four-slot MBR and mirrored GPT with
//! 128 entries. Validate both copies before editing. Sectors are 512 bytes.
//! The logical partitions of an MBR are read, and never changed.
#![forbid(unsafe_code)]
mod dos;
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
fn intact(f: &mut File, at: usize) -> Result<bool> {
    let mut h = read(f, at * 512, 512)?;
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
    pub sectors: usize,
    pub gpt: bool,
    pub id: String,
    pub first: usize,
    pub last: usize,
    /// On a DOS disk, the logical partitions follow the four primary ones.
    pub slots: Vec<Option<Partition>>,
    /// The sectors of the boot records of the logical partitions.
    pub records: Vec<usize>,
    /// What is odd about the table that was read.
    pub notes: Vec<String>,
    /// The table is one that `load` read.
    loaded: bool,
    /// A boot record of an extended partition holds something, even if no
    /// logical partition can be made out.
    chained: bool,
    /// The disk has a GPT that its MBR hides.
    hidden: bool,
}
impl Table {
    pub fn new(sectors: usize, gpt: bool) -> Result<Self> {
        let mut table = Self::empty(sectors, gpt)?;
        let id = random()?;
        table.id = if gpt {
            id.to_string().to_ascii_uppercase()
        } else {
            format!("0x{:08x}", long(&id.0, 0))
        };
        Ok(table)
    }
    fn empty(sectors: usize, gpt: bool) -> Result<Self> {
        if sectors < if gpt { 68 } else { 2 } {
            return Err(invalid());
        }
        Ok(Self {
            sectors,
            gpt,
            id: String::new(),
            first: if gpt {
                if sectors > 8192 {
                    2048
                } else {
                    34
                }
            } else {
                1
            },
            last: sectors - if gpt { 34 } else { 1 },
            slots: vec![None; if gpt { 128 } else { 4 }],
            records: Vec::new(),
            notes: Vec::new(),
            loaded: false,
            chained: false,
            hidden: false,
        })
    }
    /// What partitions are aligned to, in sectors: 1 MiB, but one sector on a
    /// disk of at most 4 MiB.
    pub fn grain(&self) -> usize {
        if self.sectors > 8192 {
            2048
        } else {
            1
        }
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
    /// Refuse to change a table with logical partitions, or one that stands in
    /// the way of a GPT.
    pub fn changeable(&self) -> Result<()> {
        if self.hidden {
            return Err(Error::other(
                "the disk has a GPT that its MBR does not show; the MBR can only be replaced by a new table, not changed",
            ));
        }
        if !self.chained {
            return Ok(());
        }
        Err(Error::other(
            "a table with logical partitions can only be shown or replaced, not changed",
        ))
    }
    /// Delete every partition.
    pub fn clear(&mut self) {
        self.slots = vec![None; if self.gpt { 128 } else { 4 }];
        self.records.clear();
        self.chained = false;
    }
    /// What `save` requires of a table.
    pub fn validate(&self) -> Result<()> {
        self.changeable()?;
        if self.first < if self.gpt { 34 } else { 1 }
            || self.last > self.sectors - if self.gpt { 34 } else { 1 }
            || self.last < self.first
        {
            return Err(invalid());
        }
        for (i, p) in self.parts() {
            if p.size == 0
                || p.start < self.first
                || p.start > self.last
                || p.size > self.last - p.start + 1
            {
                return Err(invalid());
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
            for (_, q) in self.parts().take_while(|(j, _)| *j < i) {
                if (!self.gpt && p.extended() && q.extended())
                    || (self.gpt && p.uuid == q.uuid)
                    || (q.start < p.start + p.size && p.start < q.start + q.size)
                {
                    return Err(Error::other("overlapping partitions or duplicate UUID"));
                }
            }
        }
        Ok(())
    }
    pub fn load(f: &mut File) -> Result<Option<Self>> {
        let bytes = bu_probe::size(f)?;
        let sectors = (bytes / 512) as usize;
        if sectors < 2 {
            return Err(invalid());
        }
        let m = read(f, 0, 512)?;
        let h = read(f, 512, 512)?;
        let protective = m[446..510].chunks_exact(16).any(|e| e[4] == 0xee);
        let gpt = &h[..8] == b"EFI PART" && (protective || m[510..] != [85, 170]);
        if m[510..] != [85, 170] {
            return if gpt { Err(invalid()) } else { Ok(None) };
        }
        let mut t = Self::empty(sectors, gpt)?;
        t.loaded = true;
        if !gpt {
            dos::load(f, &m, &mut t)?;
            // The protective entry with a damaged type, without its entry, or
            // before a damaged header. A DOS table that took the place of a
            // GPT has partitions elsewhere.
            t.hidden = (protective || t.parts().all(|(_, p)| p.start == 1))
                && (intact(f, 1)? || intact(f, sectors - 1)?);
            if t.hidden {
                let note = "The disk has a GPT that its MBR does not show, or whose first header is damaged.";
                t.notes.push(note.into());
            }
            return Ok(Some(t));
        } else {
            // Replacing a hybrid MBR would silently discard its other slots.
            if m[450] != 238 || m[462..510].iter().any(|&v| v != 0) {
                return Err(invalid());
            }
            // Validate both copies against the geometry recorded before growth.
            let end = quad(&h, 32);
            if end < 67 || end >= sectors {
                return Err(invalid());
            }
            let sectors = end + 1;
            t.sectors = sectors;
            let backup = read(f, (sectors - 1) * 512, 512)?;
            let entries = read(f, 1024, 16384)?;
            if entries != read(f, (sectors - 33) * 512, 16384)? || h[40..72] != backup[40..72] {
                return Err(invalid());
            }
            for (mut header, here, other, pos) in [
                (h.clone(), 1, sectors - 1, 2),
                (backup, sectors - 1, 1, sectors - 33),
            ] {
                let check = long(&header, 16);
                put32(&mut header, 16, 0);
                if &header[..8] != b"EFI PART"
                    || long(&header, 12) != 92
                    || crc32(0, &header[..92]) as usize != check
                    || quad(&header, 24) != here
                    || quad(&header, 32) != other
                    || quad(&header, 72) != pos
                    || long(&header, 80) != 128
                    || long(&header, 84) != 128
                    || long(&header, 88) != crc32(0, &entries) as usize
                {
                    return Err(invalid());
                }
            }
            t.first = quad(&h, 40);
            t.last = quad(&h, 48);
            t.id = guid(&h[56..]).to_string().to_ascii_uppercase();
            for (slot, e) in t.slots.iter_mut().zip(entries.chunks_exact(128)) {
                if e[..16] == [0; 16] {
                    continue;
                }
                let start = quad(e, 32);
                let size = quad(e, 40)
                    .checked_sub(start)
                    .and_then(|v| v.checked_add(1))
                    .ok_or_else(invalid)?;
                let name = String::from_utf16(
                    &e[56..]
                        .chunks_exact(2)
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .take_while(|v| *v != 0)
                        .collect::<Vec<_>>(),
                )
                .map_err(|_| invalid())?;
                *slot = Some(Partition {
                    start,
                    size,
                    kind: guid(e).to_string().to_ascii_uppercase(),
                    uuid: guid(&e[16..]),
                    name,
                    attributes: quad(e, 48),
                    boot: false,
                    entry: None,
                })
            }
        }
        t.validate()?;
        Ok(Some(t))
    }
    /// Whether `save` can write this table here, before anything is changed.
    pub fn check(&self, f: &mut File) -> Result<()> {
        self.validate()?;
        if bu_probe::size(f)? / 512 != self.sectors as u64 {
            return Err(invalid());
        }
        if bu_probe::sector(f)? != 512 {
            return Err(Error::other("only 512-byte sectors are supported"));
        }
        dos::check(f, self)?;
        Ok(())
    }
    pub fn save(&self, f: &mut File) -> Result<()> {
        self.check(f)?;
        let n = self.sectors;
        let mut m = read(f, 0, 512)?;
        m[440..].fill(0);
        m[510..].copy_from_slice(&[85, 170]);
        if self.gpt {
            let id = Uuid::parse(self.id.as_bytes()).ok_or_else(invalid)?;
            m[447..454].copy_from_slice(&[0, 2, 0, 238, 255, 255, 255]);
            put32(&mut m, 454, 1);
            put32(&mut m, 458, (n - 1).min(u32::MAX as usize));
            let mut a = vec![0; 16384];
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
            for (here, other, pos) in [(n - 1, 1, n - 33), (1, n - 1, 2)] {
                let mut h = [0; 512];
                h[..8].copy_from_slice(b"EFI PART");
                put32(&mut h, 8, 65536);
                put32(&mut h, 12, 92);
                set(&mut h, 24, here);
                set(&mut h, 32, other);
                set(&mut h, 40, self.first);
                set(&mut h, 48, self.last);
                h[56..72].copy_from_slice(&guid(&id.0).0);
                set(&mut h, 72, pos);
                put32(&mut h, 80, 128);
                put32(&mut h, 84, 128);
                put32(&mut h, 88, crc32(0, &a) as usize);
                let check = crc32(0, &h[..92]);
                put32(&mut h, 16, check as usize);
                write(f, pos * 512, &a)?;
                write(f, here * 512, &h)?;
            }
        } else {
            let id =
                u32::from_str_radix(self.id.trim_start_matches("0x"), 16).map_err(|_| invalid())?;
            put32(&mut m, 440, id as usize);
            for (i, p) in self.parts() {
                let e = &mut m[446 + (i - 1) * 16..];
                let [first, last] = dos::positions(p);
                e[0] = if p.boot { 128 } else { 0 };
                e[1..4].copy_from_slice(&first);
                e[4] = u8::from_str_radix(&p.kind, 16).map_err(|_| invalid())?;
                e[5..8].copy_from_slice(&last);
                put32(e, 8, p.start);
                put32(e, 12, p.size)
            }
            for (_, p) in self.parts().filter(|(_, p)| p.extended() && !p.kept()) {
                // An empty boot record, whatever the disk had there before.
                let mut record = [0; 72];
                record[70..].copy_from_slice(&[85, 170]);
                write(f, p.start * 512 + 440, &record)?;
            }
            for at in [n - 1, 1] {
                if !self.loaded && read(f, at * 512, 8)? == b"EFI PART" {
                    write(f, at * 512, &[0; 8])?
                }
            }
        }
        write(f, 0, &m)?;
        f.sync_all()
    }
}
