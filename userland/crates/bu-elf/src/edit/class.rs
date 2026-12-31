//! The parts of a file in the form of the other class: its headers, what its sections hold, and
//! its relocations.
use super::{
    parts::{Part, ALLOC},
    *,
};
use crate::{
    kinds::relocation_name,
    layout::{file, program},
};

/// SHT_HASH, SHT_DYNAMIC, SHT_DYNSYM, SHT_RELR, and SHT_GNU_HASH: a dynamic linker reads these
/// tables, whose rows have the size of the class.
const TABLES: [u32; 5] = [5, 6, 11, 19, 0x6fff_fff6];

/// Whether a program loader or a dynamic linker reads tables of this file. Those are of the class
/// and of the machine that the file is linked for.
pub(super) fn dynamic(elf: &Elf) -> bool {
    let table =
        |s: &Section| TABLES.contains(&s.kind) || matches!(s.kind, 4 | 9) && s.flags & ALLOC != 0;
    elf.programs.iter().any(|p| p.kind == 2) || elf.sections.iter().any(table)
}

/// The relocations of x86-64 and of i386 that mean the same: an absolute or a relative value of
/// 32, 16, or 8 bits (AMD64 and Intel386 psABIs, "Relocation Types"). A call through the
/// procedure linkage table is a relative value too.
const SAME: [(u32, u32); 7] = [
    (0, 0),
    (10, 1),
    (2, 2),
    (12, 20),
    (13, 21),
    (14, 22),
    (15, 23),
];

/// Give the relocations the types of another machine or class.
pub(super) fn relocations(parts: &mut [Part], from: u16, to: u16) -> Result<()> {
    let known = |kind: u32| match (from, to) {
        (62, 3) => {
            let kind = match kind {
                11 => 10,
                4 => 2,
                kind => kind,
            };
            SAME.iter().find(|s| s.0 == kind).map(|s| s.1)
        }
        (3, 62) => {
            let kind = if kind == 4 { 2 } else { kind };
            SAME.iter().find(|s| s.1 == kind).map(|s| s.0)
        }
        _ => None,
    };
    for p in parts.iter_mut().filter(|p| p.live()) {
        for row in p.rows.iter_mut().flat_map(|r| &mut r.rows) {
            row.kind = known(row.kind).ok_or_else(|| {
                let (name, section) = (relocation_name(from, row.kind), &p.name);
                let section = String::from_utf8_lossy(section);
                Error::other(format!(
                    "cannot give {name} in `{section}' the form of another format"
                ))
            })?;
        }
    }
    Ok(())
}

/// Give the file header and the program headers the form of `to`. The image keeps its places.
pub(super) fn headers(
    data: &mut Vec<u8>,
    elf: &Elf,
    parts: &[Part],
    to: Layout,
    wrong: impl Fn(&[u8], u64) -> Error,
) -> Result<()> {
    let from = elf.layout;
    let (old, new) = (from.file_header(), to.file_header());
    let count = elf.programs.len();
    let start = elf.phoff as usize;
    let end = start + count * from.program_header();
    let rows: Vec<Vec<u8>> = match count {
        0 => Vec::new(),
        _ => data[start..end]
            .chunks(from.program_header())
            .map(<[u8]>::to_vec)
            .collect(),
    };
    let table = if count != 0 && start != old {
        start
    } else {
        new
    };
    let last = table + count * to.program_header();
    // What the old headers took is free. Whatever else the new ones reach has to be empty.
    if count != 0 {
        data[start..end].fill(0);
    }
    data[16..old].fill(0);
    if count == 0 {
        data.truncate(new);
    }
    rewrite::grow(data, last, 0)?;
    let taken = |s: &&Part| {
        let (first, size) = (s.offset as usize, s.size as usize);
        let meets = |a: usize, b: usize| first < b && first.saturating_add(size) > a;
        s.mapped && s.kind != 8 && size != 0 && (meets(0, new) || meets(table, last))
    };
    let used = |n: &u8| *n != 0;
    if parts.iter().any(|s| taken(&s))
        || data[old.min(new)..new].iter().any(used)
        || data[table..last].iter().any(used)
    {
        return Err(bad(
            "not enough room for the program headers of another class",
        ));
    }
    data[4] = if to.wide { 2 } else { 1 };
    to.put_half(data, 16, elf.kind);
    to.put_word(data, 20, 1);
    to.put_word(data, to.at(file::FLAGS), elf.flags);
    to.put_half(data, to.at(file::EHSIZE), new as u16);
    to.put_half(data, to.at(file::SHENTSIZE), to.section_header() as u16);
    if count == 0 {
        return Ok(());
    }
    to.put_address(data, to.at(file::PHOFF), table as u64);
    to.put_half(data, to.at(file::PHENTSIZE), to.program_header() as u16);
    to.put_half(data, to.at(file::PHNUM), count as u16);
    for (i, row) in rows.iter().enumerate() {
        let get = |place| from.address(row, from.at(place));
        let kind = from.word(row, 0);
        let (mut offset, mut align) = (get(program::OFFSET), get(program::ALIGN));
        let (mut addr, mut paddr) = (get(program::VADDR), get(program::PADDR));
        let (mut size, mut memory) = (get(program::FILESZ), get(program::MEMSZ));
        let headers = start as u64;
        let delta = (last as u64).wrapping_sub(end as u64);
        match kind {
            // PT_PHDR
            6 => {
                let moved = (table as u64).wrapping_sub(headers);
                offset = table as u64;
                addr = addr.wrapping_add(moved);
                paddr = paddr.wrapping_add(moved);
                size = (last - table) as u64;
                memory = size;
                align = to.address_size() as u64;
            }
            // PT_GNU_STACK describes no part of the file.
            0x6474_e551 => align = to.address_size() as u64,
            // A segment that ends with the headers still does.
            1 if offset <= headers && offset + size == end as u64 && memory == size => {
                size = size.wrapping_add(delta);
                memory = size;
            }
            _ => {
                let note = parts.iter().zip(&elf.sections).find(|(p, s)| {
                    let same = (p.align, p.data.len() as u64) == (s.align, s.size);
                    s.kind == 7 && p.mapped && !same && (p.offset, s.size) == (offset, size)
                });
                if let Some((note, _)) = note {
                    size = note.data.len() as u64;
                    memory = size;
                    align = note.align;
                }
            }
        }
        let place = table + i * to.program_header();
        to.put_word(data, place, kind);
        to.put_word(
            data,
            place + to.at(program::FLAGS),
            from.word(row, from.at(program::FLAGS)),
        );
        for (at, value, what, fits) in [
            (program::OFFSET, offset, "offset", to.holds(offset)),
            (program::VADDR, addr, "address", to.holds_address(addr)),
            (
                program::PADDR,
                paddr,
                "load address",
                to.holds_address(paddr),
            ),
            (program::FILESZ, size, "size", to.holds(size)),
            (program::MEMSZ, memory, "size in memory", to.holds(memory)),
            (program::ALIGN, align, "alignment", to.holds(align)),
        ] {
            if !fits {
                return Err(wrong(
                    format!("program header {i}: {what}").as_bytes(),
                    value,
                ));
            }
            to.put_address(data, place + to.at(at), value);
        }
    }
    Ok(())
}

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
    // The notes of a wider class keep an alignment of four bytes, as the reference leaves it.
    p.align = p.align.min(to.address_size() as u64);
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
            let end = size.checked_add(8)?;
            let row = rows.get(..end)?;
            if from.word(rows, 0) == STACK {
                if size != from.address_size() {
                    return None;
                }
                let limit = from.address(row, 8);
                if !to.holds(limit) {
                    return None;
                }
                let at = out.len();
                out.extend(&row[..8]);
                out.resize(at + 8 + to.address_size(), 0);
                to.put_word(&mut out, at + 4, to.address_size() as u32);
                to.put_address(&mut out, at + 8, limit);
            } else {
                out.extend(row);
            }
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
    // The size of the stack has the size of an address.
    let small = words(&[4, 12, 5, gnu, 1, 4, 0x20_0000]);
    let large = words(&[4, 16, 5, gnu, 1, 8, 0x20_0000, 0]);
    assert_eq!(properties(&small, narrow, wide).as_ref(), Some(&large));
    assert_eq!(properties(&large, wide, narrow).as_ref(), Some(&small));
    let huge = words(&[4, 16, 5, gnu, 1, 8, 0, 1]);
    assert_eq!(properties(&huge, wide, narrow), None);
    // The padding of the last property is missing.
    let mut cut = words(&[4, 32, 5, gnu, 0xc000_0002, 4, 3, 0, 0xc000_8002, 4, 1, 0]);
    cut.truncate(44);
    cut[4] = 28;
    assert_eq!(properties(&cut, wide, narrow), None);
}
