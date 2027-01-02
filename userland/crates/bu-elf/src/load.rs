//! Reading a file, or only the parts of a large one that a report looks at.
use crate::{layout::file, Elf, Layout, Section};
use std::{
    fs::File,
    io::{self, Read},
    ops::Range,
    os::unix::fs::FileExt,
};

/// What a report looks at.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Parts {
    All,
    /// All but the debugging information.
    Kept,
    /// The headers, and the tables of symbols with their names and versions, and the lists of
    /// names for link-time optimization.
    Symbols,
    /// The headers and the names of the sections.
    Headers,
}
impl Parts {
    fn has(self, s: &Section) -> bool {
        let tables = matches!(s.kind, 2 | 3 | 6 | 11 | 18 | 0x6fff_fffd..=0x6fff_ffff);
        self == Self::Symbols && (tables || bu_ar::lto::holds(s.name))
    }
}
/// Whether a section has debugging information that a program runs without.
pub fn debugging(name: &[u8], flags: u64) -> bool {
    let starts = [
        &b".debug"[..],
        b".zdebug",
        b".stab",
        b".gnu.debuglto_.debug_",
        b".gnu.linkonce.wi.",
    ];
    flags & 2 == 0 && (name == b".gdb_index" || starts.iter().any(|s| name.starts_with(s)))
}
/// What is left of a file of this size without its debugging information. None if that shares
/// bytes with other parts.
fn kept(elf: &Elf, size: u64) -> Option<Vec<(u64, u64)>> {
    let mut all = Vec::new();
    for s in elf.sections.iter().filter(|s| !matches!(s.kind, 0 | 8)) {
        all.push((s.offset, s.size, debugging(s.name, s.flags)));
    }
    all.extend(elf.programs.iter().map(|p| (p.offset, p.filesz, false)));
    let table = elf.sections.len() * elf.layout.section_header();
    all.push((elf.shoff, table as u64, false));
    all.retain(|part| part.1 > 0 || !part.2);
    all.sort();
    let (mut wanted, mut at, mut end) = (Vec::new(), 0, 0);
    for (start, length, left_out) in all {
        if left_out {
            if start < end {
                return None;
            }
            wanted.push((at, start - at));
            at = start + length;
            end = at;
        } else {
            if start < at {
                return None;
            }
            end = end.max(start + length);
        }
    }
    wanted.push((at, size - at));
    Some(wanted)
}

/// A file below this size is read whole.
const LARGE: u64 = 1 << 18;

/// The bytes of the file. The parts that were not asked for can be zero, and of a large file
/// that is no ELF file and is only to be shown, all but its first bytes, which tell that.
pub fn load(mut input: File, parts: Parts) -> io::Result<Vec<u8>> {
    let about = input.metadata()?;
    if parts != Parts::All && about.is_file() && about.len() >= LARGE {
        if let Some(bytes) = some(&input, about.len() as usize, parts) {
            return Ok(bytes);
        }
    }
    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes)?;
    Ok(bytes)
}
/// As many zeros, if the system has the memory. Memory that nothing was written to takes no room.
fn zeros(size: usize) -> Option<Vec<u8>> {
    // Without this question, a refusal would end the program.
    let mut probe = Vec::<u8>::new();
    probe.try_reserve_exact(size).ok()?;
    drop(std::hint::black_box(probe));
    Some(vec![0; size])
}
/// None for a file with anything unusual, whose bytes then tell what it is.
fn some(input: &File, size: usize, parts: Parts) -> Option<Vec<u8>> {
    let mut bytes = zeros(size)?;
    let fill = |bytes: &mut [u8], range: Range<usize>| {
        let at = range.start as u64;
        input.read_exact_at(bytes.get_mut(range)?, at).ok()
    };
    fill(&mut bytes, 0..4096)?;
    let Some(l) = Layout::of(&bytes) else {
        return (parts != Parts::Kept).then_some(bytes);
    };
    let half = |bytes: &[u8], place| usize::from(l.half(bytes, l.at(place)));
    // Both are 0 in a file with too many for these fields.
    let (count, names) = (half(&bytes, file::SHNUM), half(&bytes, file::SHSTRNDX));
    let (start, row) = (l.address(&bytes, l.at(file::SHOFF)), l.section_header());
    let start = usize::try_from(start).ok().filter(|at| *at >= 64)?;
    if count == 0 || names >= count {
        return None;
    }
    fill(&mut bytes, start..start.checked_add(count * row)?)?;
    let programs = usize::try_from(l.address(&bytes, l.at(file::PHOFF))).ok()?;
    let end = programs.checked_add(half(&bytes, file::PHNUM) * l.program_header())?;
    if end > 4096 {
        fill(&mut bytes, programs..end)?;
    }
    let header = start + names * row;
    let place = |at| usize::try_from(l.address(&bytes[header..], l.at(at))).ok();
    let (at, length) = (
        place(crate::layout::section::OFFSET)?,
        place(crate::layout::section::SIZE)?,
    );
    fill(&mut bytes, at..at.checked_add(length)?)?;
    let elf = Elf::parse(&bytes).ok()?;
    if parts == Parts::Kept {
        for (at, length) in kept(&elf, size as u64)? {
            fill(&mut bytes, at as usize..(at + length) as usize)?;
        }
        return Some(bytes);
    }
    let sections = elf.sections.iter().filter(|s| parts.has(s));
    let segments = elf.programs.iter().filter(|p| matches!(p.kind, 2 | 3));
    let wanted: Vec<_> = sections
        .map(|s| (s.offset, s.size))
        .chain(segments.map(|p| (p.offset, p.filesz)))
        .collect();
    for (at, length) in wanted {
        // `parse` found these inside the file.
        fill(&mut bytes, at as usize..(at + length) as usize)?;
    }
    Some(bytes)
}

#[test]
fn memory_that_is_not_there_is_no_end() {
    assert_eq!(zeros(5000), Some(vec![0; 5000]));
    assert_eq!(zeros(isize::MAX as usize), None);
}
#[test]
fn a_part_of_a_file_has_the_same_symbols() {
    let path = std::env::current_exe().unwrap();
    let all = load(File::open(&path).unwrap(), Parts::All).unwrap();
    let some = load(File::open(&path).unwrap(), Parts::Symbols).unwrap();
    assert_eq!(all.len(), some.len());
    // The tests are no ELF file on macOS.
    let (Ok(all), Ok(some)) = (Elf::parse(&all), Elf::parse(&some)) else {
        return;
    };
    assert!(some.section(b".text").unwrap().data.iter().all(|b| *b == 0));
    let names = |e: &Elf| -> Vec<_> {
        let table = e.section(b".symtab").unwrap();
        let symbols = e.symbols(table).unwrap();
        symbols.iter().map(|s| (s.name.to_vec(), s.value)).collect()
    };
    assert!(names(&all).len() > 100);
    assert_eq!(names(&all), names(&some));
}
