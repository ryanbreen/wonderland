//! ELF objects of 32 and 64 bits in both byte orders, System V gABI chapters 4 and 5.
#![forbid(unsafe_code)]
#[derive(Clone, Debug, Default)]
pub struct Section<'a> {
    pub name: &'a [u8],
    pub kind: u32,
    pub flags: u64,
    pub addr: u64,
    pub offset: u64,
    pub size: u64,
    pub link: u32,
    pub info: u32,
    pub align: u64,
    pub entsize: u64,
    pub data: &'a [u8],
}
#[derive(Clone, Copy)]
pub struct Symbol<'a> {
    pub name: &'a [u8],
    pub value: u64,
    pub size: u64,
    pub info: u8,
    pub other: u8,
    /// The index of the section, zero for none, or a reserved index above `RESERVED`.
    pub shndx: usize,
}
/// What is added to the reserved indices, whose numbers a file of very many sections has too.
pub const RESERVED: usize = 0xffff_0000;
pub const ABSOLUTE: usize = RESERVED | 0xfff1;
pub const COMMON: usize = RESERVED | 0xfff2;
pub struct Program<'a> {
    pub kind: u32,
    pub flags: u32,
    pub offset: u64,
    pub addr: u64,
    pub paddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
    pub data: &'a [u8],
}
pub struct Elf<'a> {
    pub bytes: &'a [u8],
    pub layout: Layout,
    pub kind: u16,
    pub machine: u16,
    pub flags: u32,
    pub entry: u64,
    pub shoff: u64,
    pub phoff: u64,
    pub shstrndx: usize,
    pub sections: Vec<Section<'a>>,
    pub programs: Vec<Program<'a>>,
    /// For `spread`, in an unlinked object of 32 bits.
    bases: Vec<u64>,
}
pub mod attributes;
pub mod cli;
pub mod contents;
pub mod debug;
pub mod edit;
pub mod functions;
pub mod kinds;
pub mod layout;
pub mod load;
pub mod names;
mod screen;
mod tables;
pub mod targets;
pub mod versions;
pub use bu_ar::lto;
pub use layout::Layout;
use layout::{file, program, section};
pub use tables::*;

type Result<T> = std::result::Result<T, &'static str>;
/// The diagnostic for a file that is not an ELF object.
pub const FORMAT: &str = "file format not recognized";
const BAD: &str = "invalid ELF table";
fn region(b: &[u8], off: u64, len: u64) -> Result<&[u8]> {
    let end = off.checked_add(len).ok_or(BAD)?;
    b.get(off as usize..end as usize).ok_or(BAD)
}
pub fn string(b: &[u8], off: u64) -> Result<&[u8]> {
    let s = b.get(off as usize..).ok_or(BAD)?;
    Ok(&s[..s.iter().position(|x| *x == 0).ok_or(BAD)?])
}
impl<'a> Elf<'a> {
    /// The file as an object: an object file has sections, and a core file has segments.
    pub fn object(b: &'a [u8]) -> Result<Self> {
        let elf = Self::parse(b)?;
        match elf.kind {
            1 if elf.shoff == 0 => Err(FORMAT),
            4 if elf.programs.is_empty() => Err(FORMAT),
            _ => Ok(elf),
        }
    }
    /// Any bytes as one section of data, in what the reference calls the binary format.
    pub fn raw(bytes: &'a [u8], wide: bool) -> Self {
        let size = bytes.len() as u64;
        let data = Section {
            name: b".data",
            kind: 1,
            flags: 3,
            size,
            align: 1,
            data: bytes,
            ..Section::default()
        };
        Self {
            bytes,
            layout: Layout { wide, little: true },
            kind: 0,
            machine: 0,
            flags: 0,
            entry: 0,
            shoff: 0,
            phoff: 0,
            shstrndx: 0,
            sections: vec![Section::default(), data],
            programs: vec![],
            bases: vec![],
        }
    }
    /// Whether this is what `raw` made. A file has no sections without a place for them.
    pub fn is_raw(&self) -> bool {
        self.kind == 0 && self.shoff == 0 && !self.sections.is_empty()
    }
    pub fn parse(b: &'a [u8]) -> Result<Self> {
        let l = Layout::of(b).ok_or(FORMAT)?;
        let header = l.file_header();
        let half = |place| l.half(b, l.at(place));
        if b.len() < header
            || b[6] != 1
            || l.word(b, 20) != 1
            || usize::from(half(file::EHSIZE)) != header
        {
            return Err(FORMAT);
        }
        let shoff = l.address(b, l.at(file::SHOFF));
        let phoff = l.address(b, l.at(file::PHOFF));
        let mut n = u64::from(half(file::SHNUM));
        let mut shstrndx = usize::from(half(file::SHSTRNDX));
        let mut np = u64::from(half(file::PHNUM));
        let (row, program) = (l.section_header(), l.program_header());
        if shoff != 0 {
            let first = region(b, shoff, row as u64)?;
            if n == 0 {
                n = l.address(first, l.at(section::SIZE))
            }
            if shstrndx == 65535 {
                shstrndx = l.word(first, l.at(section::LINK)) as usize
            }
            if np == 65535 {
                np = l.word(first, l.at(section::INFO)) as u64
            }
        }
        if n != 0 && (shoff < header as u64 || usize::from(half(file::SHENTSIZE)) != row)
            || np != 0 && (phoff < header as u64 || usize::from(half(file::PHENTSIZE)) != program)
        {
            return Err(BAD);
        }
        let mut sections = Vec::new();
        for s in region(b, shoff, n.checked_mul(row as u64).ok_or(BAD)?)?.chunks_exact(row) {
            let get = |place| l.address(s, l.at(place));
            let kind = l.word(s, 4);
            let (offset, size) = (get(section::OFFSET), get(section::SIZE));
            sections.push(Section {
                name: b"",
                kind,
                flags: get(section::FLAGS),
                addr: get(section::ADDR),
                offset,
                size,
                link: l.word(s, l.at(section::LINK)),
                info: l.word(s, l.at(section::INFO)),
                align: get(section::ALIGN),
                entsize: get(section::ENTSIZE),
                data: if matches!(kind, 0 | 8) {
                    &[]
                } else {
                    region(b, offset, size)?
                },
            });
        }
        if shstrndx != 0 {
            let names = sections.get(shstrndx).ok_or(BAD)?.data;
            for (i, s) in sections.iter_mut().enumerate() {
                s.name = string(names, l.word(b, shoff as usize + i * row) as u64)?
            }
        }
        let mut programs = Vec::new();
        for p in region(b, phoff, np * program as u64)?.chunks_exact(program) {
            let get = |place| l.address(p, l.at(place));
            let (offset, filesz) = (get(program::OFFSET), get(program::FILESZ));
            programs.push(Program {
                kind: l.word(p, 0),
                flags: l.word(p, l.at(program::FLAGS)),
                offset,
                addr: get(program::VADDR),
                paddr: get(program::PADDR),
                filesz,
                memsz: get(program::MEMSZ),
                align: get(program::ALIGN),
                // An emptied segment may keep an offset past the end of the file.
                data: if filesz == 0 {
                    &[]
                } else {
                    region(b, offset, filesz)?
                },
            });
        }
        Ok(Self {
            bytes: b,
            layout: l,
            kind: l.half(b, 16),
            machine: l.half(b, 18),
            flags: l.word(b, l.at(file::FLAGS)),
            entry: l.address(b, l.at(file::ENTRY)),
            shoff,
            phoff,
            shstrndx,
            bases: if !l.wide && l.half(b, 16) == 1 {
                contents::bases(&sections)
            } else {
                vec![]
            },
            sections,
            programs,
        })
    }
    /// The digits of an address in the reports that show all of them.
    pub fn digits(&self) -> usize {
        self.layout.address_size() * 2
    }
    pub fn section(&self, name: &[u8]) -> Option<&Section<'a>> {
        self.sections.iter().find(|s| s.name == name)
    }
    pub fn symbols(&self, s: &Section<'a>) -> Result<Vec<Symbol<'a>>> {
        let mut symbols = read_symbols(self.layout, s.data, self.symbol_names(s)?)?;
        if let Some(more) = self.extended(s) {
            for (i, symbol) in symbols.iter_mut().enumerate() {
                self.extend(symbol, more, i)?
            }
        }
        Ok(symbols)
    }
    /// The names that an unlinked object has for link-time optimization, if it has any.
    pub fn optimized(&self) -> Option<Vec<bu_ar::lto::Name<'a>>> {
        let sections = self.sections.iter().filter(|s| bu_ar::lto::holds(s.name));
        let sections: Vec<_> = sections.map(|s| (s.name, s.data)).collect();
        bu_ar::lto::names(&sections).filter(|_| self.kind == 1)
    }
    /// One symbol of a table, by its index.
    fn symbol(&self, s: &Section<'a>, index: usize) -> Result<Symbol<'a>> {
        let names = self.symbol_names(s)?;
        let row = s.data.chunks_exact(self.layout.symbol()).nth(index);
        let mut symbol = read_symbol(self.layout, row.ok_or(BAD)?, names)?;
        if symbol.shndx == ELSEWHERE {
            if let Some(more) = self.extended(s) {
                self.extend(&mut symbol, more, index)?
            }
        }
        Ok(symbol)
    }
    /// The section indices that have no room in the symbols of a table: SHT_SYMTAB_SHNDX.
    fn extended(&self, table: &Section) -> Option<&'a [u8]> {
        let of = |s: &&Section| {
            let link = self.sections.get(s.link as usize);
            s.kind == 18 && link.is_some_and(|t| std::ptr::eq(t.data, table.data))
        };
        self.sections.iter().rev().find(of).map(|s| s.data)
    }
    fn extend(&self, symbol: &mut Symbol, more: &[u8], index: usize) -> Result<()> {
        if symbol.shndx == ELSEWHERE {
            let word = more.chunks_exact(4).nth(index).ok_or(BAD)?;
            symbol.shndx = self.layout.word(word, 0) as usize;
        }
        Ok(())
    }
    /// The strings of a table of symbols, whose own form is checked too.
    fn symbol_names(&self, s: &Section<'a>) -> Result<&'a [u8]> {
        let size = self.layout.symbol() as u64;
        if !matches!(s.kind, 2 | 11) || s.entsize != size || !s.size.is_multiple_of(size) {
            return Err(BAD);
        }
        Ok(self.sections.get(s.link as usize).ok_or(BAD)?.data)
    }
}
/// SHN_XINDEX: another section has the index.
const ELSEWHERE: usize = RESERVED | 0xffff;
fn read_symbols<'a>(l: Layout, data: &[u8], names: &'a [u8]) -> Result<Vec<Symbol<'a>>> {
    data.chunks_exact(l.symbol())
        .map(|b| read_symbol(l, b, names))
        .collect()
}
fn read_symbol<'a>(l: Layout, b: &[u8], names: &'a [u8]) -> Result<Symbol<'a>> {
    use layout::symbol::*;
    Ok(Symbol {
        name: string(names, l.word(b, 0) as u64)?,
        info: b[l.at(INFO)],
        other: b[l.at(OTHER)],
        shndx: match l.half(b, l.at(SHNDX)).into() {
            n @ 0xff00.. => RESERVED | n,
            n => n,
        },
        value: l.address(b, l.at(VALUE)),
        size: l.address(b, l.at(SIZE)),
    })
}

pub fn dynamic_tag(tag: u64) -> &'static str {
    match tag {
        0 => "NULL",
        1 => "NEEDED",
        2 => "PLTRELSZ",
        3 => "PLTGOT",
        4 => "HASH",
        5 => "STRTAB",
        6 => "SYMTAB",
        7 => "RELA",
        8 => "RELASZ",
        9 => "RELAENT",
        10 => "STRSZ",
        11 => "SYMENT",
        12 => "INIT",
        13 => "FINI",
        14 => "SONAME",
        15 => "RPATH",
        16 => "SYMBOLIC",
        17 => "REL",
        18 => "RELSZ",
        19 => "RELENT",
        20 => "PLTREL",
        21 => "DEBUG",
        22 => "TEXTREL",
        23 => "JMPREL",
        24 => "BIND_NOW",
        25 => "INIT_ARRAY",
        26 => "FINI_ARRAY",
        27 => "INIT_ARRAYSZ",
        28 => "FINI_ARRAYSZ",
        29 => "RUNPATH",
        30 => "FLAGS",
        0x6ffffef5 => "GNU_HASH",
        32 => "PREINIT_ARRAY",
        33 => "PREINIT_ARRAYSZ",
        35 => "RELRSZ",
        36 => "RELR",
        37 => "RELRENT",
        0x6ffffff0 => "VERSYM",
        0x6ffffff9 => "RELACOUNT",
        0x6ffffffa => "RELCOUNT",
        0x6ffffffb => "FLAGS_1",
        0x6ffffffc => "VERDEF",
        0x6ffffffd => "VERDEFNUM",
        0x6ffffffe => "VERNEED",
        0x6fffffff => "VERNEEDNUM",
        _ => "UNKNOWN",
    }
}
