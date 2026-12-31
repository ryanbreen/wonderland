//! What the sections of an object hold, in the form of the other class.
use super::{parts::Part, *};

/// SHT_HASH, SHT_DYNAMIC, SHT_DYNSYM, SHT_RELR, and SHT_GNU_HASH: a dynamic linker reads these
/// tables, whose rows have the size of the class.
const TABLES: [u32; 5] = [5, 6, 11, 19, 0x6fff_fff6];

/// Give a section's contents the form of `to`. The sizes of the most tables are written anew
/// elsewhere, and most contents are the same in both classes.
pub(super) fn turn(p: &mut Part, from: Layout, to: Layout) -> Result<()> {
    let turned = match &p.name[..] {
        _ if TABLES.contains(&p.kind) || matches!(p.kind, 4 | 9) => None,
        // The addresses of a probe have the size of the class.
        b".note.stapsdt" => None,
        b".note.gnu.property" if p.kind == 7 => properties(&p.data, from, to),
        _ => return Ok(()),
    };
    let turned = turned.ok_or_else(|| {
        let name = String::from_utf8_lossy(&p.name);
        Error::other(format!("cannot give `{name}' the form of another class"))
    })?;
    p.data = turned.into();
    Ok(())
}

/// The notes of .note.gnu.property, whose properties are padded to the size of an address (Linux
/// extensions to the gABI, "Program Property").
fn properties(mut notes: &[u8], from: Layout, to: Layout) -> Option<Vec<u8>> {
    const HEAD: usize = 16;
    /// GNU_PROPERTY_STACK_SIZE, which is itself of the size of an address.
    const STACK: u32 = 1;
    let mut out = Vec::new();
    while !notes.is_empty() {
        let head = notes.get(..HEAD)?;
        let size = from.word(head, 4) as usize;
        // NT_GNU_PROPERTY_TYPE_0
        if (from.word(head, 0), from.word(head, 8)) != (4, 5) || head[12..] != *b"GNU\0" {
            return None;
        }
        let end = HEAD.checked_add(size)?;
        let mut rows = notes.get(HEAD..end)?;
        notes = notes
            .get(end.next_multiple_of(from.address_size())..)
            .unwrap_or_default();
        let start = out.len();
        out.extend(head);
        while !rows.is_empty() {
            let size = from.word(rows.get(..8)?, 4) as usize;
            if from.word(rows, 0) == STACK {
                return None;
            }
            let end = size.checked_add(8)?;
            out.extend(rows.get(..end)?);
            out.resize(out.len().next_multiple_of(to.address_size()), 0);
            rows = rows.get(end.next_multiple_of(from.address_size())..)?;
        }
        let size = u32::try_from(out.len() - start - HEAD).ok()?;
        to.put_word(&mut out, start + 4, size);
    }
    Some(out)
}

#[test]
fn properties_have_the_padding_of_their_class() {
    let layout = |wide| Layout { wide, little: true };
    let words = |list: &[u32]| {
        list.iter()
            .flat_map(|n| n.to_le_bytes())
            .collect::<Vec<u8>>()
    };
    let gnu = u32::from_le_bytes(*b"GNU\0");
    let (narrow, wide) = (layout(false), layout(true));
    let small = words(&[4, 24, 5, gnu, 0xc000_0002, 4, 3, 0xc000_8002, 4, 1]);
    let large = words(&[4, 32, 5, gnu, 0xc000_0002, 4, 3, 0, 0xc000_8002, 4, 1, 0]);
    assert_eq!(properties(&small, narrow, wide).as_ref(), Some(&large));
    assert_eq!(properties(&large, wide, narrow).as_ref(), Some(&small));
    // The padding of the last property is missing.
    let mut cut = large;
    cut.truncate(44);
    cut[4] = 28;
    assert_eq!(properties(&cut, wide, narrow), None);
}
