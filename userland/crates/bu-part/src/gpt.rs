//! A GUID partition table, which has two copies: one behind the MBR, and one
//! that ends at the end of the disk. A damaged one is made good by the other.
use super::{crc32, guid, intact, invalid, long, put32, quad, read, set, Partition, Scheme, Table};
use bu_uuid::Uuid;
use std::{
    fs::File,
    io::{Error, Result},
};

/// Whether the disk has a GPT: a protective entry in its MBR, and a header.
pub(super) fn is_there(f: &mut File, h: &[u8], sectors: usize, sector: usize) -> Result<bool> {
    Ok(&h[..8] == b"EFI PART" || intact(f, sectors - 1, sector)?)
}

/// Whether the GPT of a disk that was larger is here: its second copy would lie behind
/// the end.
pub(super) fn is_cut(f: &mut File, sectors: usize, sector: usize) -> Result<bool> {
    Ok(intact(f, 1, sector)? && quad(&read(f, sector, 512)?, 32) >= sectors)
}

/// The sectors that a table of this many entries takes, each entry of 128 bytes.
pub(super) fn width(entries: usize, sector: usize) -> usize {
    (entries * 128).div_ceil(sector)
}

/// More entries than this are neither read nor made. The usual number is 128.
const MOST: usize = 1 << 17;

/// The header in sector AT and its entries, unless they are damaged. They follow the
/// first header, and end before the second. One that is good and made otherwise is
/// refused.
fn copy(f: &mut File, at: usize, sector: usize) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    if !intact(f, at, sector)? {
        return Ok(None);
    }
    let h = read(f, at * sector, 512)?;
    let count = long(&h, 80);
    let pos = if at == 1 { 2 } else { at.saturating_sub(width(count, sector)) };
    if long(&h, 12) != 92
        || quad(&h, 72) != pos
        || long(&h, 84) != 128
        || !(1..=MOST).contains(&count)
        || pos < 2
    {
        return Err(invalid());
    }
    let entries = read(f, pos * sector, count * 128)?;
    let good = crc32(0, &entries) as usize == long(&h, 88);
    Ok(good.then_some((h, entries)))
}

/// The sectors where a header can be, and is by its first bytes: behind the MBR, where that one
/// names the second copy, and at the end of the disk.
pub(super) fn headers(f: &mut File, sectors: usize, sector: usize) -> Result<Vec<usize>> {
    let mut found = Vec::new();
    let mut named = None;
    for at in [Some(1), None, Some(sectors - 1)] {
        let Some(at) = at.or(named).filter(|at| (1..sectors).contains(at) && !found.contains(at)) else {
            continue;
        };
        let h = read(f, at * sector, 512)?;
        if &h[..8] == b"EFI PART" {
            named = named.or(Some(quad(&h, 32)));
            found.push(at);
        }
    }
    Ok(found)
}

/// Whether no copy is whole.
pub(super) fn is_corrupt(f: &mut File, sectors: usize, sector: usize) -> Result<bool> {
    for at in headers(f, sectors, sector)? {
        match copy(f, at, sector) {
            Ok(None) => {}
            Err(e) if e.raw_os_error().is_some() => return Err(e),
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// The sector of the header of a copy that is whole, and the sectors of its entries: those of
/// the first copy, unless that is damaged.
pub(super) fn good(f: &mut File, sectors: usize, sector: usize) -> Result<Option<(usize, usize)>> {
    let first = copy(f, 1, sector).map(|found| found.map(|(_, entries)| (1, width(entries.len() / 128, sector))));
    match whole(first)? {
        None => whole(second(f, sectors, sector).map(|found| found.map(|(at, (_, entries))| (at, width(entries.len() / 128, sector))))),
        found => Ok(found),
    }
}

/// The same of the second copy alone, if it is at the end of the disk, where it is found without
/// the first one.
pub(super) fn last(f: &mut File, sectors: usize, sector: usize) -> Result<Option<(usize, usize)>> {
    let at = sectors - 1;
    let found = whole(copy(f, at, sector).map(|found| {
        let found = found.filter(|(h, _)| quad(h, 32) == 1);
        found.map(|(_, entries)| (at, width(entries.len() / 128, sector)))
    }));
    found
}

/// A copy that is made otherwise is none.
fn whole(found: Result<Option<(usize, usize)>>) -> Result<Option<(usize, usize)>> {
    match found {
        Err(e) if e.raw_os_error().is_none() => Ok(None),
        found => found,
    }
}

/// The second copy, when the first is damaged, and the sector of its header. A disk that has
/// grown has it where the first header says, even if the entries behind that one are torn.
fn second(f: &mut File, sectors: usize, sector: usize) -> Result<Option<(usize, (Vec<u8>, Vec<u8>))>> {
    let mut refused = None;
    for at in headers(f, sectors, sector)?.into_iter().filter(|at| *at != 1) {
        match copy(f, at, sector) {
            Ok(Some(found)) if quad(&found.0, 32) == 1 => return Ok(Some((at, found))),
            Err(e) => refused = Some(e),
            Ok(_) => {}
        }
    }
    refused.map_or(Ok(None), Err)
}

/// Read the table behind the protective MBR M.
pub(super) fn load(f: &mut File, m: &[u8], sectors: usize, sector: usize) -> Result<Table> {
    let mut t = Table::empty(sectors, Scheme::Gpt, sector)?;
    t.loaded = true;
    // Replacing a hybrid MBR would silently discard its other slots.
    if m[450] != 238 || m[462..510].iter().any(|&v| v != 0) {
        return Err(invalid());
    }
    t.pmbr_boot = m[446] == 128 && m[450] == 0xee;
    let (told, whole) = (long(m, 458), (sectors - 1).min(u32::MAX as usize));
    if told != whole && told != u32::MAX as usize {
        t.notes.push(format!(
            "GPT PMBR size mismatch ({told} != {whole}) will be corrected by write."
        ));
    }
    let (h, entries) = match copy(f, 1, sector)? {
        Some((h, entries)) => {
            // Where the second copy is counts, and not where the disk ends: the
            // disk may have grown since.
            let end = quad(&h, 32);
            if end < 2 * width(entries.len() / 128, sector) + 3 || end >= sectors {
                return Err(invalid());
            }
            t.sectors = end + 1;
            t.displaced = t.sectors != sectors;
            let note = match copy(f, end, sector)? {
                None => Some("The backup GPT table is corrupt, but the primary appears OK, so that will be used."),
                Some((other, same)) if same != entries || other[40..72] != h[40..72] => {
                    Some("The backup GPT table is not the same as the primary, which will be used.")
                }
                _ if t.displaced => Some(DISPLACED),
                _ => None,
            };
            t.notes.extend(note.map(String::from));
            (h, entries)
        }
        None => {
            let (end, found) = second(f, sectors, sector)?.ok_or_else(invalid)?;
            t.sectors = end + 1;
            t.displaced = t.sectors != sectors;
            t.notes.push("The primary GPT table is corrupt, but the backup appears OK, so that will be used.".into());
            t.notes.extend(t.displaced.then(|| DISPLACED.into()));
            found
        }
    };
    t.slots = vec![None; entries.len() / 128];
    t.first = quad(&h, 40);
    t.last = quad(&h, 48);
    t.id = guid(&h[56..]).to_string().to_ascii_uppercase();
    for (slot, e) in t.slots.iter_mut().zip(entries.chunks_exact(128)) {
        *slot = decode(e)?;
    }
    t.validate()?;
    Ok(t)
}

/// The partition of an entry, if it has one.
fn decode(e: &[u8]) -> Result<Option<Partition>> {
    if e[..16] == [0; 16] {
        return Ok(None);
    }
    let start = quad(e, 32);
    let size = quad(e, 40).checked_sub(start).and_then(|v| v.checked_add(1)).ok_or_else(invalid)?;
    let units = e[56..].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let name = String::from_utf16(&units.take_while(|v| *v != 0).collect::<Vec<_>>()).map_err(|_| invalid())?;
    Ok(Some(Partition {
        start,
        size,
        kind: guid(e).to_string().to_ascii_uppercase(),
        uuid: guid(&e[16..]),
        name,
        attributes: quad(e, 48),
        boot: false,
        entry: None,
    }))
}

fn encode(e: &mut [u8], p: &Partition) -> Result<()> {
    e.fill(0);
    let kind = Uuid::parse(p.kind.as_bytes()).ok_or_else(invalid)?;
    e[..16].copy_from_slice(&guid(&kind.0).0);
    e[16..32].copy_from_slice(&guid(&p.uuid.0).0);
    for (at, n) in [(32, p.start), (40, p.last()), (48, p.attributes)] {
        set(e, at, n);
    }
    for (b, v) in e[56..].chunks_exact_mut(2).zip(p.name.encode_utf16()) {
        b.copy_from_slice(&v.to_le_bytes())
    }
    Ok(())
}

/// What the table is on the disk: the end of the protective MBR, from the identifier on, and
/// both copies, the first with its header in front. A table that was read keeps what it does not
/// change, also where nobody knows what it means.
pub(super) fn images(f: &mut File, t: &Table) -> Result<[(usize, Vec<u8>); 3]> {
    let (size, width, count) = (t.sector, t.width(), t.slots.len());
    let disk = bu_probe::size(f)? as usize / size;
    let had = if t.loaded { good(f, disk, size)? } else { None };

    let mut m = vec![0; 72];
    let whole = (disk - 1).min(u32::MAX as usize);
    if had.is_some() {
        m = read(f, 440, 72)?;
    } else {
        m[6..14].copy_from_slice(&[0, 0, 2, 0, 238, 255, 255, 255]);
        put32(&mut m, 14, 1);
        put32(&mut m, 18, whole);
        m[70..].copy_from_slice(&[85, 170]);
    }
    if (m[6] == 128) != t.pmbr_boot {
        m[6] = if t.pmbr_boot { 128 } else { 0 };
    }
    if ![whole, u32::MAX as usize].contains(&long(&m, 18)) {
        put32(&mut m, 18, whole);
    }

    let (mut h, mut a) = (vec![0; size], Vec::new());
    match had {
        Some((at, width)) => {
            h = read(f, at * size, size)?;
            a = read(f, if at == 1 { 2 } else { at - width } * size, width * size)?;
            if count * 128 < long(&h, 80) * 128 {
                a[count * 128..].fill(0);
            }
        }
        None => {
            h[..8].copy_from_slice(b"EFI PART");
            put32(&mut h, 8, 65536);
            put32(&mut h, 12, 92);
            put32(&mut h, 84, 128);
        }
    }
    a.resize(width * size, 0);
    for (slot, e) in t.slots.iter().zip(a.chunks_exact_mut(128)) {
        let old = decode(e).unwrap_or(None);
        match slot {
            None if e[..16] != [0; 16] => e.fill(0),
            None => {}
            Some(p) if old.is_some_and(|old| old.is_same(p)) => {}
            Some(p) => encode(e, p)?,
        }
    }
    let id = Uuid::parse(t.id.as_bytes()).ok_or_else(invalid)?;
    h[56..72].copy_from_slice(&guid(&id.0).0);
    set(&mut h, 40, t.first);
    set(&mut h, 48, t.last);
    put32(&mut h, 80, count);
    put32(&mut h, 88, crc32(0, &a[..count * 128]) as usize);
    let end = t.sectors - 1;
    let mut header = |here: usize, other: usize, pos: usize| {
        for (at, n) in [(24, here), (32, other), (72, pos)] {
            set(&mut h, at, n);
        }
        put32(&mut h, 16, 0);
        let check = crc32(0, &h[..92]);
        put32(&mut h, 16, check as usize);
        h.clone()
    };
    let first = [&header(1, end, 2)[..], &a].concat();
    let second = [&a[..], &header(end, 1, end - width)].concat();
    Ok([(440, m), (size, first), ((end - width) * size, second)])
}

/// Why a table cannot have as many entries as were asked for.
pub const CROWDED: &str = "Not enough space for new partition table!";

/// What is told of a disk that has grown.
pub const DISPLACED: &str = "The backup GPT table is not on the end of the device.";

impl Table {
    /// Let the table have all SECTORS of a disk that has grown since the table
    /// was written.
    pub fn grow(&mut self, sectors: usize) {
        if !self.is_gpt() || self.sectors >= sectors {
            return;
        }
        self.sectors = sectors;
        self.last = self.high();
        self.displaced = false;
        for note in self.notes.iter_mut().filter(|note| *note == DISPLACED) {
            note.push_str(" This problem will be corrected by write.")
        }
    }

    /// Put the second copy right behind the last partition. The result is the sector where
    /// its header was.
    pub fn shrink(&mut self) -> Result<usize> {
        let last = self.parts().map(|(_, p)| p.last()).max();
        let last = last.ok_or_else(|| Error::other("there is no partition to put it behind"))?;
        let old = self.sectors - 1;
        // The reference leaves one sector between them.
        let sectors = last + self.width() + 3;
        if sectors < self.sectors {
            self.sectors = sectors;
            self.last = self.high();
            self.displaced = true;
        }
        Ok(old)
    }

    /// Give the table this many entries. Its partitions stay as they are.
    pub fn resize(&mut self, entries: usize) -> Result<()> {
        if let Some((i, _)) = self.parts().last().filter(|(i, _)| *i > entries) {
            return Err(Error::other(format!("Partition {i} is there. Delete it first.")));
        }
        let ends = 2 + width(entries, self.sector);
        let high = self.sectors.saturating_sub(ends);
        let outside = |p: &Partition| p.start < ends || p.last() > high;
        if entries > MOST || high < ends || self.parts().any(|(_, p)| outside(p)) {
            return Err(Error::other(CROWDED));
        }
        self.slots.resize(entries, None);
        (self.first, self.last) = (ends, high);
        Ok(())
    }

    /// Give a table without partitions room for this many.
    pub fn reserve(&mut self, entries: usize) -> Result<()> {
        if entries > MOST || self.sectors < 2 * width(entries, self.sector) + 4 {
            return Err(Error::other(CROWDED));
        }
        self.slots = vec![None; entries];
        self.first = self.first.max(self.low());
        self.last = self.high();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::tests::image;

    /// Six entries, as sfdisk 2.41.5 writes them for `table-length: 6`, and the second copy
    /// where its --relocate gpt-bak-mini puts it.
    #[test]
    fn a_table_has_as_many_entries_as_its_header_says() {
        let mut f = image("short-gpt", 65536, |_| ());
        let mut t = Table::new(65536, Scheme::Gpt, 512).unwrap();
        t.reserve(6).unwrap();
        assert_eq!((t.first, t.last), (2048, 65532));
        let part = |start| Partition {
            kind: "0FC63DAF-8483-4772-8E79-3D69D8477DE4".into(),
            uuid: Uuid::parse(b"11111111-2222-3333-4444-555555555555").unwrap(),
            start,
            size: 2048,
            boot: false,
            name: String::new(),
            attributes: 0,
            entry: None,
        };
        t.slots[5] = Some(part(2048));
        t.save(&mut f).unwrap();
        let mut t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!((t.slots.len(), t.last, t.displaced), (6, 65532, false));
        assert_eq!(t.parts().next().unwrap().0, 6);
        assert_eq!(quad(&read(&mut f, 65535 * 512, 512).unwrap(), 72), 65533);

        t.reserve(128).unwrap();
        assert!(t.shrink().is_err(), "nothing is behind no partition");
        t.slots[0] = Some(part(2048));
        assert_eq!(t.shrink().unwrap(), 65535);
        t.save(&mut f).unwrap();
        let mut t = Table::load(&mut f).unwrap().unwrap();
        assert!(t.displaced);
        assert_eq!((t.sectors, t.last), (4130, 4096));
        // The next change puts the second copy at the end again.
        t.grow(65536);
        assert_eq!((t.last, t.displaced), (65502, false));
        assert!(t.reserve(200_000).is_err());
        // A partition is never lost, and never in the way.
        let uuid = Uuid::parse(b"11111111-2222-3333-4444-555555555556").unwrap();
        t.slots[4] = Some(Partition { uuid, ..part(20480) });
        assert!(t.resize(4).is_err() && t.resize(20480 * 4).is_err());
        t.resize(5).unwrap();
        assert_eq!((t.slots.len(), t.first, t.last), (5, 4, 65532));
        t.save(&mut f).unwrap();
        let t = Table::load(&mut f).unwrap().unwrap();
        assert_eq!((t.slots.len(), t.parts().count()), (5, 2));
        let mut large = Table::new(1 << 22, Scheme::Gpt, 512).unwrap();
        assert!(large.reserve(MOST).is_ok() && large.reserve(MOST + 1).is_err());
    }
}
