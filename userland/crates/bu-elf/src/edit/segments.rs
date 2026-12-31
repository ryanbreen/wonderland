//! The loaded part of an executable: its program headers and the bytes they map.
use super::{
    parts::{Part, ALLOC},
    *,
};
use crate::{
    layout::{file, program::*, Place},
    Layout,
};

const LOAD: u32 = 1;

/// What follows the program headers in the image, as the input has it.
pub(super) fn extent(elf: &Elf) -> Range<usize> {
    let first = elf.phoff as usize + elf.programs.len() * elf.layout.program_header();
    let ends = elf
        .programs
        .iter()
        .map(|p| p.offset.saturating_add(p.filesz) as usize);
    first..ends.max().unwrap_or(0).max(first)
}

/// Copy the image but for `kept`, with zeros where a section was removed. With `hollow`, only the
/// sections that kept their contents take space. The program headers have the form of
/// the output, `to`, whose file header the caller writes.
pub(super) fn image(
    elf: &Elf,
    parts: &mut [Part],
    gone: &[bool],
    hollow: bool,
    to: Layout,
    kept: &Range<usize>,
) -> Result<Vec<u8>> {
    let from = elf.layout;
    let step = to.program_header();
    let (mut table, mut first) = (
        elf.phoff as usize,
        elf.phoff as usize + elf.programs.len() * from.program_header(),
    );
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
    if from != to {
        // Headers of the other class take the place of the old ones.
        let held = parts.iter().filter(|p| p.live() && p.mapped && p.kind != 8);
        let limit = held.map(|p| p.offset).min().unwrap_or(first as u64);
        table = to.file_header();
        first = first.max(table + elf.programs.len() * step);
        if first as u64 > limit {
            return Err(bad("the program headers of this format do not fit"));
        }
        rewrite::grow(&mut data, first, 0)?;
        data[from.file_header().min(table)..first].fill(0);
        to.put_address(&mut data, to.at(file::PHOFF), table as u64);
        to.put_half(&mut data, to.at(file::PHENTSIZE), step as u16);
        to.put_half(&mut data, to.at(file::PHNUM), elf.programs.len() as u16);
        for (i, p) in elf.programs.iter().enumerate() {
            let row = &mut data[table + i * step..][..step];
            to.put_word(row, 0, p.kind);
            to.put_word(row, to.at(FLAGS), p.flags);
            for (place, value) in [
                (OFFSET, p.offset),
                (VADDR, p.addr),
                (PADDR, p.paddr),
                (FILESZ, p.filesz),
                (MEMSZ, p.memsz),
                (ALIGN, p.align),
            ] {
                to.put_address(row, to.at(place), value);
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
            to.put_address(&mut data, row + to.at(place), value);
        };
        let Some(&head) = live.first() else {
            if !members.is_empty() {
                // Nothing is left for the segment to describe.
                [
                    (OFFSET, 0),
                    (PADDR, 0),
                    (FILESZ, 0),
                    (MEMSZ, 0),
                    (ALIGN, to.address_size() as u64),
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
        let lma = to.lma.wrapping_sub(load_address(elf, from.addr));
        for &n in &live {
            let (old, new) = (&elf.sections[n], &parts[n]);
            if new.addr.wrapping_sub(old.addr) != vma
                || new.lma.wrapping_sub(load_address(elf, old.addr)) != lma
            {
                return Err(bad("cannot move part of a loaded segment"));
            }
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
