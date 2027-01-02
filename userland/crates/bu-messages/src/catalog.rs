//! One message catalog, read from the layout in "The Format of GNU MO Files" of
//! the GNU gettext manual. Offsets and lengths come from the file, so they are
//! checked, and an entry that does not fit is not there.
use crate::plural;
use std::{cmp::Ordering, path::Path};

/// A larger file is not read. The catalogs of whole compilers take a few MiB.
const SIZE_LIMIT: u64 = 16 << 20;
/// A header has a few lines.
const HEADER_LIMIT: usize = 1 << 14;

pub struct Catalog {
    bytes: Vec<u8>,
    big_endian: bool,
    count: usize,
    /// The table of the original strings, sorted, and the parallel table of
    /// their translations.
    ids: usize,
    texts: usize,
}

impl Catalog {
    pub fn open(path: &Path) -> Option<Self> {
        let bytes = crate::read(path, SIZE_LIMIT)?;
        Self::parse(bytes)
    }

    pub fn parse(bytes: Vec<u8>) -> Option<Self> {
        let big_endian = match bytes.first_chunk()? {
            [0x95, 0x04, 0x12, 0xde] => true,
            [0xde, 0x12, 0x04, 0x95] => false,
            _ => return None,
        };
        let mut catalog = Self {
            bytes,
            big_endian,
            count: 0,
            ids: 0,
            texts: 0,
        };
        // Any minor revision can be read, and majors 0 and 1 are known.
        if catalog.word(4)? >> 16 > 1 {
            return None;
        }
        catalog.count = catalog.word(8)?;
        catalog.ids = catalog.word(12)?;
        catalog.texts = catalog.word(16)?;
        let size = catalog.count.checked_mul(8)?;
        for table in [catalog.ids, catalog.texts] {
            catalog.slice(table, size)?;
        }
        Some(catalog)
    }

    /// The character set that the header names.
    pub fn charset(&self) -> Option<&[u8]> {
        let name = plural::after(self.header(), b"charset=")?;
        name.split(u8::is_ascii_whitespace).next()
    }

    /// Which form the header selects for a count. Without a count it is the first.
    pub fn form(&self, count: Option<u64>) -> Option<usize> {
        match count {
            None => Some(0),
            Some(n) => plural::form(self.header(), n),
        }
    }

    /// The empty message is translated to the header.
    pub fn header(&self) -> &[u8] {
        let header = self.find(b"").unwrap_or_default();
        &header[..header.len().min(HEADER_LIMIT)]
    }

    /// The translation of `id`: all forms, with a NUL byte between two.
    pub fn find(&self, id: &[u8]) -> Option<&[u8]> {
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let middle = low + (high - low) / 2;
            // A plural follows its singular, which alone is compared.
            let entry = self.string(self.ids, middle)?;
            // One byte more than `id` is enough to tell, whatever length the file claims.
            let start = &entry[..entry.len().min(id.len() + 1)];
            let singular = start.split(|&b| b == 0).next()?;
            match singular.cmp(id) {
                Ordering::Less => low = middle + 1,
                Ordering::Greater => high = middle,
                Ordering::Equal => return self.string(self.texts, middle),
            }
        }
        None
    }

    fn string(&self, table: usize, index: usize) -> Option<&[u8]> {
        let row = table.checked_add(index.checked_mul(8)?)?;
        let length = self.word(row)?;
        self.slice(self.word(row.checked_add(4)?)?, length)
    }

    fn word(&self, offset: usize) -> Option<usize> {
        let bytes = *self.slice(offset, 4)?.first_chunk()?;
        let word = match self.big_endian {
            true => u32::from_be_bytes(bytes),
            false => u32::from_le_bytes(bytes),
        };
        usize::try_from(word).ok()
    }

    fn slice(&self, offset: usize, length: usize) -> Option<&[u8]> {
        self.bytes.get(offset..offset.checked_add(length)?)
    }
}

/// A catalog of these messages and their translations, which are sorted by message: the header, both
/// tables, no hash table, and the strings, in the order of the manual's picture.
pub fn build<T: AsRef<[u8]>>(entries: &[(T, T)], big_endian: bool) -> Vec<u8> {
    let word = |n: usize| match big_endian {
        true => (n as u32).to_be_bytes(),
        false => (n as u32).to_le_bytes(),
    };
    let count = entries.len();
    let (ids, texts) = (28, 28 + 8 * count);
    let mut offset = texts + 8 * count;
    let mut bytes = Vec::new();
    for n in [0x9504_12de, 0, count, ids, texts, 0, offset] {
        bytes.extend(word(n));
    }
    let strings = entries.iter().map(|e| e.0.as_ref());
    let strings = strings.chain(entries.iter().map(|e| e.1.as_ref()));
    for string in strings.clone() {
        bytes.extend(word(string.len()));
        bytes.extend(word(offset));
        offset += string.len() + 1;
    }
    for string in strings {
        bytes.extend(string);
        bytes.push(0);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRENCH: &[(&[u8], &[u8])] = &[
        (b"", b"Content-Type: text/plain; charset=UTF-8\nPlural-Forms: nplurals=2; plural=n>1;\n"),
        (b"file\0files", b"fichier\0fichiers"),
        (b"hello", b"bonjour"),
        (b"menu\x04open", b"ouvrir"),
        (b"raw", b"a\xffb"),
    ];

    #[test]
    fn both_byte_orders() {
        for big_endian in [false, true] {
            let catalog = Catalog::parse(build(FRENCH, big_endian)).unwrap();
            assert_eq!(catalog.charset(), Some(&b"UTF-8"[..]));
            assert_eq!([None, Some(0), Some(2)].map(|n| catalog.form(n)), [Some(0), Some(0), Some(1)]);
            for (id, expected) in [
                ("hello", Some(&b"bonjour"[..])),
                ("file", Some(b"fichier\0fichiers")),
                ("menu\x04open", Some(b"ouvrir")),
                ("raw", Some(b"a\xffb")),
                ("", Some(FRENCH[0].1)),
                ("files", None),
                ("fil", None),
                ("open", None),
                ("zebra", None),
            ] {
                assert_eq!(catalog.find(id.as_bytes()), expected, "{id:?}");
            }
        }
    }

    /// Cut the catalog at each length, and put extreme values in each word of
    /// the header and the tables. An access out of bounds would panic.
    #[test]
    fn damage_gives_a_translation_or_nothing() {
        let look = |bytes: &[u8]| {
            let catalog = Catalog::parse(bytes.to_vec())?;
            for id in FRENCH.iter().map(|e| e.0) {
                catalog.find(id.split(|&b| b == 0).next().unwrap());
                catalog.form(Some(2));
            }
            catalog.find(b"raw").map(<[u8]>::to_vec)
        };
        for big_endian in [false, true] {
            let good = build(FRENCH, big_endian);
            let strings = 28 + 16 * FRENCH.len();
            assert_eq!(look(&good).unwrap(), b"a\xffb");
            for length in 0..good.len() - 1 {
                assert_eq!(look(&good[..length]), None, "{length}");
            }
            for offset in (0..strings).step_by(4) {
                let length = good.len() as u32;
                for value in [0, 1, 7, length - 1, length, 1 << 31, u32::MAX - 7, u32::MAX] {
                    let mut bytes = good.clone();
                    let value = match big_endian {
                        true => value.to_be_bytes(),
                        false => value.to_le_bytes(),
                    };
                    bytes[offset..offset + 4].copy_from_slice(&value);
                    look(&bytes);
                }
            }
        }
        let mut next = build(FRENCH, false);
        next[6] = 2;
        assert_eq!(look(&next), None);
    }
}
