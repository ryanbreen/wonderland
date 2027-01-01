//! The names in an object made for link-time optimization. Its ordinary symbol table says
//! nothing of them: the compiler keeps a list for the linker in `.gnu.lto_.symtab.HASH`, and
//! what each name stands for in `.gnu.lto_.ext_symtab.HASH`. Both layouts were worked out
//! from objects that the compiler made.
//!
//! With `-ffat-lto-objects` an object has its machine code too, and an ordinary table. That one also
//! has the names that the list lacks, such as those of an asm statement.
//!
//! A name in the first is the name and the group it belongs to, each ended by NUL, a byte
//! for how it is defined, one for its visibility, its size in eight bytes, and its number in
//! four. The second has a version, and for each name two bytes: 1 for a function or 2 for
//! data, and 1 for data that starts as zero.

const TABLE: &[u8] = b".gnu.lto_.symtab.";
const MORE: &[u8] = b".gnu.lto_.ext_symtab.";
/// What follows the two texts of a name.
const REST: usize = 14;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Name<'a> {
    pub name: &'a [u8],
    how: u8,
    what: [u8; 2],
}

impl Name<'_> {
    pub fn defined(&self) -> bool {
        !matches!(self.how, 2 | 3)
    }
    pub fn weak(&self) -> bool {
        matches!(self.how, 1 | 3)
    }
    /// The letter that nm prints.
    pub fn class(&self) -> u8 {
        match (self.how, self.what) {
            (1, _) => b'W',
            (2, _) => b'U',
            (3, _) => b'w',
            (4, _) => b'C',
            (_, [2, 1]) => b'B',
            (_, [2, _]) => b'D',
            _ => b'T',
        }
    }
}

/// Whether a section of this name belongs to the lists.
pub fn holds(section: &[u8]) -> bool {
    section.starts_with(TABLE) || section.starts_with(MORE)
}

/// Whether an ordinary symbol of this name says that the object has no machine code.
pub fn slim(name: &[u8]) -> bool {
    name == b"__gnu_lto_slim"
}

/// Whether a section of this name is only for the compiler, and the names in it too.
pub fn inner(section: &[u8]) -> bool {
    section.starts_with(b".gnu.debuglto_")
}

/// The names in the sections of an object, each given by its name and contents. None where
/// the object has no such list, or one that is not whole.
pub fn names<'a>(sections: &[(&[u8], &'a [u8])]) -> Option<Vec<Name<'a>>> {
    let mut all = None;
    for (section, mut table) in sections {
        let Some(hash) = section.strip_prefix(TABLE) else {
            continue;
        };
        let mut more = sections
            .iter()
            .find(|(name, _)| name.strip_prefix(MORE) == Some(hash))
            .and_then(|(_, data)| data.strip_prefix(&[1]))
            .unwrap_or_default()
            .chunks_exact(2);
        let names = all.get_or_insert_with(Vec::new);
        while !table.is_empty() {
            let name = text(&mut table)?;
            text(&mut table)?;
            let rest = table.get(..REST)?;
            table = &table[REST..];
            names.push(Name {
                name,
                how: rest[0],
                what: more.next().map_or([0, 0], |b| [b[0], b[1]]),
            });
        }
    }
    all
}

fn text<'a>(table: &mut &'a [u8]) -> Option<&'a [u8]> {
    let end = table.iter().position(|b| *b == 0)?;
    let (text, rest) = table.split_at(end);
    *table = &rest[1..];
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_that_is_cut_is_no_list() {
        let whole = b"one\0\0\x00\x00\x08\0\0\0\0\0\0\0\x05\0\0\0";
        let more: &[u8] = b"\x01\x02\x01";
        let of = |table| {
            names(&[
                (&b".gnu.lto_.symtab.ab"[..], table),
                (b".gnu.lto_.ext_symtab.ab", more),
            ])
        };
        let found = of(&whole[..]).unwrap();
        assert_eq!(
            (found.len(), found[0].name, found[0].class()),
            (1, &b"one"[..], b'B')
        );
        for end in 1..whole.len() {
            assert_eq!(of(&whole[..end]), None, "{end}");
        }
        assert_eq!(names(&[(b".text", b"one")]), None);
    }
}
