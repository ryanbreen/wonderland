//! One message catalog, read from the layout in "The Format of GNU MO Files" of
//! the GNU gettext manual. Offsets and lengths come from the file, so they are
//! checked, and an entry that does not fit is not there.
use crate::{
    output::{self, Output},
    plural,
};
use bu_locale::charset::Charset;
use std::{cmp::Ordering, fs::File, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

/// A larger file is not read. The catalogs of whole compilers take a few MiB.
const SIZE_LIMIT: u64 = 16 << 20;

pub struct Catalog {
    bytes: Vec<u8>,
    big_endian: bool,
    count: usize,
    /// The table of the original strings, sorted, and the parallel table of
    /// their translations.
    ids: usize,
    texts: usize,
    /// Without one, the bytes of a translation stay as they are.
    charset: Option<Charset>,
}

impl Catalog {
    pub fn open(path: &Path) -> Option<Self> {
        // A pipe in place of a catalog does not block.
        let nonblock = bu_sys::OpenFlags::NONBLOCK as i32;
        let file = File::options()
            .read(true)
            .custom_flags(nonblock)
            .open(path)
            .ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() || metadata.len() > SIZE_LIMIT {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(SIZE_LIMIT).read_to_end(&mut bytes).ok()?;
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
            charset: None,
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
        catalog.charset = match plural::after(catalog.header(), b"charset=") {
            None => None,
            Some(name) => {
                let mut words = name.split(u8::is_ascii_whitespace);
                Some(output::charset(words.next()?)?)
            }
        };
        Some(catalog)
    }

    /// The translation of `id`. With a count, the form that the header selects.
    /// All forms are converted, so one that has no conversion spoils the others,
    /// as in the reference.
    pub fn translate<'a>(
        &self,
        id: &[u8],
        count: Option<u64>,
        output: impl FnOnce() -> &'a Output,
    ) -> Option<Vec<u8>> {
        let forms = output().convert(self.charset, self.find(id)?)?;
        let mut forms = forms.split(|&b| b == 0);
        let first = forms.next()?;
        let form = match count {
            None => 0,
            Some(n) => plural::form(self.header(), n)?,
        };
        // Without that many forms the first one counts.
        let text = match form {
            0 => first,
            form => forms.nth(form - 1).unwrap_or(first),
        };
        Some(text.to_vec())
    }

    /// The empty message is translated to the header.
    fn header(&self) -> &[u8] {
        self.find(b"").unwrap_or_default()
    }

    fn find(&self, id: &[u8]) -> Option<&[u8]> {
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let middle = low + (high - low) / 2;
            // A plural follows its singular, which alone is compared.
            let entry = self.string(self.ids, middle)?;
            let singular = entry.split(|&b| b == 0).next()?;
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

#[cfg(test)]
pub mod tests {
    use super::*;
    /// Build a catalog byte by byte, in the order of the manual's picture: the
    /// header, both tables, no hash table, and the strings. `entries` is sorted.
    pub fn build(entries: &[(&[u8], &[u8])], big_endian: bool) -> Vec<u8> {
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
        let strings = entries.iter().map(|e| e.0);
        let strings = strings.chain(entries.iter().map(|e| e.1));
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

    const FRENCH: &[(&[u8], &[u8])] = &[
        (
            b"",
            b"Content-Type: text/plain; charset=UTF-8\nPlural-Forms: nplurals=2; plural=n>1;\n",
        ),
        (b"file\0files", b"fichier\0fichiers"),
        (b"hello", b"bonjour"),
        (b"menu\x04open", b"ouvrir"),
        (b"raw", b"a\xffb"),
    ];

    #[test]
    fn both_byte_orders() {
        for big_endian in [false, true] {
            let catalog = Catalog::parse(build(FRENCH, big_endian)).unwrap();
            for (id, count, expected) in [
                ("hello", None, Some(&b"bonjour"[..])),
                ("hello", Some(5), Some(b"bonjour")),
                ("file", None, Some(b"fichier")),
                ("file", Some(0), Some(b"fichier")),
                ("file", Some(2), Some(b"fichiers")),
                ("menu\x04open", None, Some(b"ouvrir")),
                ("raw", None, Some(b"a\xffb")),
                ("", None, Some(FRENCH[0].1)),
                ("files", None, None),
                ("open", None, None),
                ("zebra", Some(1), None),
            ] {
                let utf8 = Output::named(b"UTF-8");
                let text = catalog.translate(id.as_bytes(), count, || &utf8);
                assert_eq!(text.as_deref(), expected, "{id:?} {count:?}");
            }
        }
    }

    #[test]
    fn character_sets() {
        for (name, to, expected) in [
            ("ISO-8859-1", "UTF-8", Some("café".as_bytes())),
            ("latin1", "UTF-8", Some("café".as_bytes())),
            ("KOI8-R", "UTF-8", Some("cafИ".as_bytes())),
            ("\"KOI8-R\"", "UTF-8", Some("cafИ".as_bytes())),
            ("KOI8-R; format=flowed", "'UTF-8'", Some("cafИ".as_bytes())),
            ("KOI8-R", "ISO-8859-5", Some(b"caf\xb8")),
            ("CP850", "ISO-8859-1//IGNORE", Some(b"caf\xda")),
            ("ISO-8859-1", "nosuch", None),
            // The bytes stay, and need not be valid.
            ("UTF-8", "utf8", Some(b"caf\xe9")),
            ("UTF-8", "ISO-8859-1", None),
            ("US-ASCII", "UTF-8", None),
            ("nosuch", "UTF-8", None),
        ] {
            let header = format!("Content-Type: text/plain; charset={name}\n");
            let entries: &[(&[u8], &[u8])] = &[(b"", header.as_bytes()), (b"cup", b"caf\xe9")];
            let output = Output::named(to.as_bytes());
            let text = Catalog::parse(build(entries, false))
                .and_then(|catalog| catalog.translate(b"cup", None, || &output));
            assert_eq!(text.as_deref(), expected, "{name} {to}");
        }
    }

    /// Cut the catalog at each length, and put extreme values in each word of
    /// the header and the tables. An access out of bounds would panic.
    #[test]
    fn damage_gives_a_translation_or_nothing() {
        let utf8 = Output::named(b"UTF-8");
        let look = |bytes: &[u8]| {
            let catalog = Catalog::parse(bytes.to_vec())?;
            for id in FRENCH.iter().map(|e| e.0) {
                let id = id.split(|&b| b == 0).next().unwrap();
                catalog.translate(id, Some(2), || &utf8);
            }
            catalog.translate(b"raw", None, || &utf8)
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
