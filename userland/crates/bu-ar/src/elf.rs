//! ELF gABI chapters 4 and 5. Read just the section directory, symbol table,
//! and linked strings, even when a member contains large debug sections.
//! Both ELF classes and both byte orders feed the ar(5) big-endian index.
use super::format::{read_table, Member, Source};
use super::{lto, Error, Result};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};

#[derive(Default)]
pub(super) struct Index {
    pub present: bool,
    members: Vec<u32>,
    names: Vec<u8>,
}

/// The status of an error that only says that the tables of one object are damaged.
pub(super) const DAMAGED: u8 = 0;
fn damaged(text: &str) -> Error {
    Error(text.into(), DAMAGED)
}

trait Input: std::io::Read + Seek {}
impl<T: std::io::Read + Seek> Input for T {}

struct Object<'a> {
    file: &'a mut dyn Input,
    start: u64,
    size: u64,
    little: bool,
    wide: bool,
}
impl Object<'_> {
    fn range(&mut self, off: u64, size: u64) -> Result<Vec<u8>> {
        if off > self.size || size > self.size - off {
            return Err(damaged("ELF table exceeds bounds"));
        }
        self.file.seek(SeekFrom::Start(self.start + off))?;
        read_table(
            self.file,
            usize::try_from(size).map_err(|_| damaged("ELF table too large"))?,
        )
    }
    fn num(&self, b: &[u8]) -> u64 {
        if self.little {
            b.iter().rev().fold(0, |v, &c| v << 8 | u64::from(c))
        } else {
            b.iter().fold(0, |v, &c| v << 8 | u64::from(c))
        }
    }
    fn section_size(&self, h: &[u8]) -> u64 {
        self.num(if self.wide { &h[32..40] } else { &h[20..24] })
    }
    fn section(&mut self, h: &[u8]) -> Result<Vec<u8>> {
        let off = if self.wide { &h[24..32] } else { &h[16..20] };
        self.range(self.num(off), self.section_size(h))
    }
    /// The names that an object for link-time optimization defines, if it is one, and its sections
    /// that are only for the compiler.
    fn optimized(
        &mut self,
        sections: &[u8],
        size: usize,
        link: usize,
        texts: u64,
    ) -> Result<Option<(Vec<Vec<u8>>, Vec<bool>)>> {
        // SHN_XINDEX: the index is in section[0].sh_link.
        let texts = match sections.get(link..link + 4) {
            Some(more) if texts == 0xffff => self.num(more),
            _ => texts,
        };
        let Some(texts) = sections.chunks_exact(size).nth(texts as usize) else {
            return Ok(None);
        };
        let texts = self.section(texts)?;
        let mut lists = Vec::new();
        let mut inner = Vec::new();
        for h in sections.chunks_exact(size) {
            let rest = texts.get(self.num(&h[..4]) as usize..).unwrap_or_default();
            let name = rest.split(|b| *b == 0).next().unwrap_or_default();
            inner.push(lto::inner(name));
            if lto::holds(name) {
                lists.push((name, self.section(h)?));
            }
        }
        let lists: Vec<_> = lists
            .iter()
            .map(|(name, data)| (*name, &data[..]))
            .collect();
        Ok(lto::names(&lists).map(|names| {
            let defined = names.iter().filter(|n| n.defined());
            (defined.map(|n| n.name.to_vec()).collect(), inner)
        }))
    }
}

impl Index {
    /// Take the names of a member. An error with the status `DAMAGED` says that some of them can be missing,
    /// and the index can go on with the next member.
    pub fn add(&mut self, input: &mut Option<File>, m: &Member, i: usize) -> Result<()> {
        let size = m.length()?;
        if size < 16 {
            return Ok(());
        }
        let mut external;
        let mut inline;
        let mut kept;
        let (file, start): (&mut dyn Input, u64) = match &m.source {
            Source::Archive(pos) => (input.as_mut().ok_or("missing archive")?, *pos),
            Source::Kept(file, pos) => {
                kept = &**file;
                (&mut kept, *pos)
            }
            Source::File(path) => {
                external = super::named(path).map_err(|e| Error::file(path, e))?;
                (&mut external, 0)
            }
            Source::Inline(bytes) => {
                inline = std::io::Cursor::new(bytes);
                (&mut inline, 0)
            }
        };
        let mut obj = Object {
            file,
            start,
            size,
            little: false,
            wide: false,
        };
        let ident = obj.range(0, 16)?;
        if !ident.starts_with(b"\x7fELF")
            || !matches!(ident[4], 1 | 2)
            || !matches!(ident[5], 1 | 2)
        {
            return Ok(());
        }
        obj.wide = ident[4] == 2;
        obj.little = ident[5] == 1;
        // Elf{32,64}_Ehdr: e_shoff, e_shentsize, e_shnum, and e_shstrndx.
        let (off, n, texts, shsize, symsize, link) = if obj.wide {
            let h = obj.range(0, 64)?;
            if obj.num(&h[58..60]) != 64 {
                return Ok(());
            }
            let (off, n) = (obj.num(&h[40..48]), obj.num(&h[60..62]));
            (off, n, obj.num(&h[62..64]), 64, 24, 40)
        } else {
            let h = obj.range(0, 52)?;
            if obj.num(&h[46..48]) != 40 {
                return Ok(());
            }
            let (off, n) = (obj.num(&h[32..36]), obj.num(&h[48..50]));
            (off, n, obj.num(&h[50..52]), 40, 16, 24)
        };
        self.present = true;
        // ELF gABI ch. 4 stores counts from SHN_LORESERVE up in
        // section[0].sh_size. e_shoff == 0 means no section table.
        let count = if n == 0 && off != 0 {
            let first = obj.range(off, shsize)?;
            obj.section_size(&first)
        } else {
            n
        };
        let size = count
            .checked_mul(shsize)
            .ok_or_else(|| damaged("ELF section count overflow"))?;
        let sections = obj.range(off, size)?;
        // Without a list that can be read, the ordinary table counts.
        let (list, trouble) = match obj.optimized(&sections, shsize as usize, link, texts) {
            Err(e) if e.1 == DAMAGED => (None, Err(e)),
            list => (list?, Ok(())),
        };
        let optimized = list.is_some();
        let (listed, inner) = list.unwrap_or_default();
        listed.iter().try_for_each(|name| self.name(name, i))?;
        let listed: HashSet<&[u8]> = listed.iter().map(|name| &name[..]).collect();
        let Some(sym) = sections
            .chunks_exact(shsize as usize)
            .find(|h| obj.num(&h[4..8]) == 2)
        else {
            return trouble;
        };
        let str_index = obj.num(&sym[link..link + 4]);
        let strings = sections
            .chunks_exact(shsize as usize)
            .nth(str_index as usize)
            .ok_or_else(|| damaged("invalid ELF string table index"))?;
        let names = obj.section(strings)?;
        let symbols = obj.section(sym)?;
        if symbols.len() % symsize != 0 {
            return Err(damaged("invalid ELF symbol table"));
        }
        let mut more = Vec::new();
        for s in symbols.chunks_exact(symsize).skip(1) {
            let (info, section) = if obj.wide {
                (s[4], &s[6..8])
            } else {
                (s[12], &s[14..16])
            };
            // STB_GLOBAL, STB_WEAK, or GNU's unique, with a definition (including common).
            if !matches!(info >> 4, 1 | 2 | 10) || obj.num(section) == 0 {
                continue;
            }
            let off = obj.num(&s[..4]) as usize;
            let rest = names
                .get(off..)
                .ok_or_else(|| damaged("invalid ELF name offset"))?;
            let len = rest
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| damaged("unterminated ELF name"))?;
            let name = &rest[..len];
            if optimized {
                if lto::slim(name) {
                    return Ok(());
                }
                let inner = inner.get(obj.num(section) as usize);
                if listed.contains(name) || inner == Some(&true) {
                    continue;
                }
            }
            more.push(name);
        }
        more.iter().try_for_each(|name| self.name(name, i))?;
        trouble
    }

    fn name(&mut self, name: &[u8], i: usize) -> Result<()> {
        if name.is_empty() {
            return Ok(());
        }
        // The first indexed member must still have a 32-bit offset.
        if self.size() + 4 + name.len() + 1 > u32::MAX as usize {
            return Err("archive exceeds 32-bit index limit".into());
        }
        self.members.try_reserve(1)?;
        self.names.try_reserve(name.len() + 1)?;
        self.members
            .push(u32::try_from(i).map_err(|_| "too many indexed members")?);
        self.names.extend_from_slice(name);
        self.names.push(0);
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }
    pub fn size(&self) -> usize {
        4 + 4 * self.members.len() + self.names.len().next_multiple_of(2)
    }
    pub fn write(&self, out: &mut File, offsets: &[u32]) -> Result<()> {
        out.write_all(&(self.members.len() as u32).to_be_bytes())?;
        for &i in &self.members {
            out.write_all(&offsets[i as usize].to_be_bytes())?;
        }
        out.write_all(&self.names)?;
        if self.names.len() % 2 != 0 {
            out.write_all(&[0])?;
        }
        Ok(())
    }
}
