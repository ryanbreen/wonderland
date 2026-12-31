//! The loaded part of an executable: its program headers and the bytes they map.
use super::{
    parts::{Part, ALLOC},
    *,
};
use crate::layout::{program::*, Place};

const LOAD: u32 = 1;

/// What follows the program headers in the image, as the input has it.
pub(super) fn extent(elf: &Elf) -> Range<usize> {
    let first = elf.phoff as usize + elf.programs.len() * elf.layout.program_header();
    // An emptied segment can keep an offset past the end.
    let ends = elf
        .programs
        .iter()
        .filter(|p| p.filesz != 0)
        .map(|p| p.offset.saturating_add(p.filesz) as usize);
    first..ends.max().unwrap_or(0).max(first)
}

/// Copy the image but for `kept`, with zeros where a section was removed. With `hollow`, only the
/// sections that kept their contents take space.
pub(super) fn image(
    elf: &Elf,
    parts: &mut [Part],
    gone: &[bool],
    hollow: bool,
    kept: &Range<usize>,
) -> Result<Vec<u8>> {
    let l = elf.layout;
    let (table, step) = (elf.phoff as usize, l.program_header());
    let first = table + elf.programs.len() * step;
    let mut end = extent(elf).end;
    if hollow {
        end = first.max(pack(elf, parts, first as u64)? as usize);
    }
    let outside = || bad("a segment extends beyond the file");
    let mut data = Vec::new();
    let head = elf.bytes.get(..first).ok_or_else(outside)?;
    if hollow {
        data.extend(head);
        rewrite::grow(&mut data, end, 0)?;
    } else {
        let whole = elf.bytes.get(..end).ok_or_else(outside)?;
        data.extend(if kept.is_empty() { whole } else { head });
        for (s, _) in elf
            .sections
            .iter()
            .zip(gone)
            .filter(|(s, g)| **g && s.kind != 8)
        {
            if let Some(bytes) = data.get_mut(s.offset as usize..(s.offset + s.size) as usize) {
                bytes.fill(0)
            }
        }
    }
    for (i, p) in elf.programs.iter().enumerate() {
        let members: Vec<usize> = (0..elf.sections.len())
            .filter(|&n| {
                let s = &elf.sections[n];
                s.flags & ALLOC != 0
                    && s.addr >= p.addr
                    && s.addr - p.addr < p.memsz
                    && (s.flags & 0x400 == 0 || p.kind == 7 || s.kind != 8)
            })
            .collect();
        let live: Vec<usize> = members
            .iter()
            .copied()
            .filter(|&n| !parts[n].gone)
            .collect();
        let row = table + i * step;
        let mut put = |place: Place, value: u64| {
            l.put_address(&mut data, row + l.at(place), value);
        };
        let Some(&head) = live.first() else {
            if !members.is_empty() {
                // Nothing is left for the segment to describe.
                [
                    (OFFSET, 0),
                    (PADDR, 0),
                    (FILESZ, 0),
                    (MEMSZ, 0),
                    (ALIGN, l.address_size() as u64),
                ]
                .iter()
                .for_each(|&(at, v)| put(at, v));
            } else if let Some(l) = elf.programs.iter().find(|l| {
                l.kind == LOAD && p.kind == 6 && p.addr >= l.addr && p.addr - l.addr < l.memsz
            }) {
                // The program headers move with the segment that maps them.
                let mapped = |n: &usize| {
                    let s = &elf.sections[*n];
                    parts[*n].mapped && s.addr >= l.addr && s.addr - l.addr < l.memsz
                };
                if let Some(n) = (0..elf.sections.len()).find(mapped) {
                    let from = elf.sections[n].addr;
                    put(VADDR, p.addr.wrapping_add(parts[n].addr.wrapping_sub(from)));
                    let lma = parts[n].lma.wrapping_sub(load_address(elf, from));
                    put(PADDR, p.paddr.wrapping_add(lma));
                }
            }
            continue;
        };
        let (from, to) = (&elf.sections[head], &parts[head]);
        let vma = to.addr.wrapping_sub(from.addr);
        let lma = |n: usize| {
            let old = load_address(elf, elf.sections[n].addr);
            parts[n].lma.wrapping_sub(old)
        };
        // A section without contents has nothing to load, so it follows the others.
        let loaded = |n: &usize| elf.sections[*n].kind != 8;
        let source = live.iter().copied().find(loaded);
        let lma_of = |n: usize| match source {
            Some(source) if !loaded(&n) => lma(source),
            _ => lma(n),
        };
        let lma = lma_of(head);
        for &n in &live {
            let (old, new) = (&elf.sections[n], &parts[n]);
            if new.addr.wrapping_sub(old.addr) != vma || lma_of(n) != lma {
                return Err(bad("cannot move part of a loaded segment"));
            }
        }
        // A loader maps whole pages, so an address and its place in the file, which stays, are the
        // same modulo the alignment.
        if p.kind == LOAD && p.align > 1 && !vma.is_multiple_of(p.align) {
            return Err(bad(
                "cannot move a loaded segment by less than its alignment",
            ));
        }
        put(VADDR, p.addr.wrapping_add(vma));
        put(PADDR, p.paddr.wrapping_add(lma));
        if hollow {
            // A segment that maps the headers starts with them.
            let start = if p.kind == LOAD && p.offset < first as u64 {
                p.offset
            } else {
                parts[head].offset
            };
            let stop = live
                .iter()
                .filter(|&&n| parts[n].kind != 8)
                .map(|&n| parts[n].offset + parts[n].size)
                .max()
                .unwrap_or(start);
            // One that maps nothing is as near to the file's start as its address allows.
            let empty = p.kind == LOAD && stop <= start && p.align != 0;
            let place = if empty { p.addr % p.align } else { start };
            put(OFFSET, place);
            put(FILESZ, stop.max(start) - start);
        }
    }
    Ok(data)
}

fn load_address(elf: &Elf, addr: u64) -> u64 {
    elf.programs
        .iter()
        .find(|p| p.kind == LOAD && addr >= p.addr && addr - p.addr < p.memsz)
        .map_or(addr, |p| p.paddr.wrapping_add(addr - p.addr))
}

/// Give each section of a hollow image an offset. A page that holds nothing takes
/// no space, and an offset still agrees with its address modulo the page size.
fn pack(elf: &Elf, parts: &mut [Part], first: u64) -> Result<u64> {
    let (mut end, mut last) = (first, first);
    for p in elf.programs.iter().filter(|p| p.kind == LOAD) {
        let page = p.align.max(1);
        let base = if p.offset < first {
            p.offset
        } else {
            end + (p.addr % page + page - end % page) % page
        };
        let mut at = base.max(first.min(base + p.filesz.max(1)));
        for part in parts
            .iter_mut()
            .filter(|s| s.live() && s.mapped && s.addr >= p.addr && s.addr - p.addr < p.memsz)
        {
            if part.kind == 8 {
                part.offset = at;
            } else {
                part.offset = base + (part.addr - p.addr);
                at = part.offset + part.size;
                last = last.max(at);
            }
        }
        end = last;
    }
    Ok(last)
}
