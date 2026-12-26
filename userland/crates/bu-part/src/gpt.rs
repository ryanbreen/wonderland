//! A GUID partition table, which has two copies: one behind the MBR, and one
//! that ends at the end of the disk. A damaged one is made good by the other.
use super::{crc32, guid, intact, invalid, long, quad, read, Partition, Table};
use std::{fs::File, io::Result};

/// Whether the disk has a GPT: a protective entry in its MBR, and a header.
pub(super) fn is_there(f: &mut File, h: &[u8], sectors: usize) -> Result<bool> {
    Ok(&h[..8] == b"EFI PART" || intact(f, sectors - 1)?)
}

/// Whether the GPT of a disk that was larger is here: its second copy would lie behind
/// the end.
pub(super) fn is_cut(f: &mut File, sectors: usize) -> Result<bool> {
    Ok(intact(f, 1)? && quad(&read(f, 512, 512)?, 32) >= sectors)
}

/// The header in sector AT and its entries from sector POS on, unless they are
/// damaged. One that is good and made otherwise than ours is refused.
fn copy(f: &mut File, at: usize, pos: usize) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    if !intact(f, at)? {
        return Ok(None);
    }
    let h = read(f, at * 512, 512)?;
    if long(&h, 12) != 92 || quad(&h, 72) != pos || long(&h, 80) != 128 || long(&h, 84) != 128 {
        return Err(invalid());
    }
    let entries = read(f, pos * 512, 16384)?;
    let good = crc32(0, &entries) as usize == long(&h, 88);
    Ok(good.then_some((h, entries)))
}

/// Read the table behind the protective MBR M.
pub(super) fn load(f: &mut File, m: &[u8], sectors: usize) -> Result<Table> {
    let mut t = Table::empty(sectors, true)?;
    t.loaded = true;
    // Replacing a hybrid MBR would silently discard its other slots.
    if m[450] != 238 || m[462..510].iter().any(|&v| v != 0) {
        return Err(invalid());
    }
    let (told, whole) = (long(m, 458), (sectors - 1).min(u32::MAX as usize));
    if told != whole && told != u32::MAX as usize {
        t.notes.push(format!(
            "GPT PMBR size mismatch ({told} != {whole}) will be corrected by write."
        ));
    }
    let (h, entries) = match copy(f, 1, 2)? {
        Some((h, entries)) => {
            // Where the second copy is counts, and not where the disk ends: the
            // disk may have grown since.
            let end = quad(&h, 32);
            if end < 67 || end >= sectors {
                return Err(invalid());
            }
            t.sectors = end + 1;
            t.displaced = t.sectors != sectors;
            let note = match copy(f, end, end - 32)? {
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
            let end = sectors - 1;
            let found = copy(f, end, end - 32)?.filter(|(h, _)| quad(h, 32) == 1);
            t.notes.push("The primary GPT table is corrupt, but the backup appears OK, so that will be used.".into());
            found.ok_or_else(invalid)?
        }
    };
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
    t.validate()?;
    Ok(t)
}

const DISPLACED: &str = "The backup GPT table is not on the end of the device.";

impl Table {
    /// Let the table have all SECTORS of a disk that has grown since the table
    /// was written.
    pub fn grow(&mut self, sectors: usize) {
        if !self.gpt || self.sectors >= sectors {
            return;
        }
        self.sectors = sectors;
        self.last = sectors - 34;
        self.displaced = false;
        for note in self.notes.iter_mut().filter(|note| *note == DISPLACED) {
            note.push_str(" This problem will be corrected by write.")
        }
    }
}
