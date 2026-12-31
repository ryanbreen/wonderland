//! Section contents as a debugger needs them: decompressed, and with the
//! relocations of an unlinked object applied.
use super::*;
use std::{
    borrow::Cow,
    cell::{Cell, OnceCell},
};

/// SHF_COMPRESSED. The contents start with a header (gABI, "Compression Header").
pub const COMPRESSED: u64 = 0x800;
const ZLIB: u32 = 1;
const ZSTD: u32 = 2;
/// The largest section this reader expands.
const LIMIT: u64 = 1 << 30;
/// The most that all debugging sections of a file expand to. A small damaged file can promise
/// far more.
const TOTAL: u64 = 2 << 30;

/// A writer that refuses more than the size that the section header promises.
struct Bounded(Vec<u8>, usize);
impl std::io::Write for Bounded {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if data.len() > self.1 - self.0.len() {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        self.0.extend(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The compression type, the size and the alignment of the original, and the stream.
pub fn compression_header(l: Layout, data: &[u8]) -> Result<(u32, u64, u64, &[u8])> {
    let (header, stream) = data.split_at_checked(l.compression_header()).ok_or(BAD)?;
    let (size, align) = (l.at((8, 4)), l.at((16, 8)));
    let kind = l.word(header, 0);
    Ok((
        kind,
        l.address(header, size),
        l.address(header, align),
        stream,
    ))
}

/// The size of the original and the stream, in GNU's older form of compression: the
/// name starts with .zdebug, and the contents with "ZLIB" and the size, high byte first.
pub fn gnu_compression<'a>(name: &[u8], data: &'a [u8]) -> Option<(u64, &'a [u8])> {
    let data = data.strip_prefix(b"ZLIB")?;
    let (size, stream) = data.split_first_chunk()?;
    name.starts_with(b".zdebug")
        .then_some((u64::from_be_bytes(*size), stream))
}

pub fn decompress(l: Layout, data: &[u8]) -> Result<Vec<u8>> {
    let (kind, size, _, stream) = compression_header(l, data)?;
    expand(kind, size, stream)
}

/// Expand the stream of GNU's older form, which is always zlib's.
pub fn decompress_gnu(size: u64, stream: &[u8]) -> Result<Vec<u8>> {
    expand(ZLIB, size, stream)
}

fn expand(kind: u32, size: u64, stream: &[u8]) -> Result<Vec<u8>> {
    if size > LIMIT {
        return Err("compressed section is too large");
    }
    let mut out = Bounded(Vec::new(), size as usize);
    let done = match kind {
        ZLIB => {
            let mut work = bu_flate::Work::default();
            bu_flate::decode(&mut &*stream, &mut out, bu_flate::Format::Zlib, &mut work).map(|_| ())
        }
        ZSTD => bu_zstd::decode(stream, &mut out),
        _ => return Err("unknown compression type"),
    };
    if done.is_err() || out.0.len() as u64 != size {
        return Err("unable to decompress section");
    }
    Ok(out.0)
}

/// The width of an absolute or relative data relocation, and whether it is relative.
fn data_relocation(machine: u16, wide: bool, kind: u32) -> Option<(usize, bool)> {
    // "Data relocations" of AAELF64 and AAELF32, and "Relocation Types" of the AMD64 and
    // Intel386 psABIs.
    if machine == 183 && !wide {
        return [(4, false), (2, false), (4, true), (2, true)]
            .get(kind.checked_sub(1)? as usize)
            .copied();
    }
    Some(match (machine, kind) {
        (183, 257) | (62, 1) => (8, false),
        (183, 258) | (62, 10 | 11) => (4, false),
        (183, 259) | (62, 12) => (2, false),
        (62, 14) => (1, false),
        (183, 260) | (62, 24) => (8, true),
        (183, 261) | (62, 2) => (4, true),
        (183, 262) | (62, 13) => (2, true),
        (62, 15) => (1, true),
        (3 | 6, 1) | (40, 2) => (4, false),
        (3 | 6, 2) | (40, 3) => (4, true),
        (3 | 6, 20) | (40, 5) => (2, false),
        (3 | 6, 21) => (2, true),
        (3 | 6, 22) | (40, 8) => (1, false),
        (3 | 6, 23) => (1, true),
        _ => return None,
    })
}

impl Section<'_> {
    /// Whether the contents are compressed, in either form.
    pub fn compressed(&self) -> bool {
        self.kind != 8
            && (self.flags & COMPRESSED != 0 || gnu_compression(self.name, self.data).is_some())
    }
}

/// Addresses of 32 bits have no room for the number of a section, so the sections get
/// places one after another.
pub(crate) fn bases(sections: &[Section]) -> Vec<u64> {
    let mut next = 0;
    let place = |s: &Section| {
        let base = next;
        next = (next + s.size.min(1 << 32) + 16).next_multiple_of(16);
        base
    };
    sections.iter().map(place).collect()
}

impl<'a> Elf<'a> {
    /// The contents of a section, expanded if they are compressed.
    pub fn contents(&self, index: usize) -> Result<Cow<'a, [u8]>> {
        let section = self.sections.get(index).ok_or(BAD)?;
        if section.flags & COMPRESSED != 0 && section.kind != 8 {
            decompress(self.layout, section.data).map(Cow::Owned)
        } else if let Some((size, stream)) = gnu_compression(section.name, section.data) {
            decompress_gnu(size, stream).map(Cow::Owned)
        } else {
            Ok(Cow::Borrowed(section.data))
        }
    }

    /// An address that is unique across the sections of an unlinked object, whose
    /// sections all start at zero.
    pub fn spread(&self, section: usize) -> u64 {
        match self.sections.get(section) {
            Some(s) if self.kind == 1 && s.flags & 2 != 0 => match self.bases.get(section) {
                Some(base) => *base,
                None => (section as u64) << 40,
            },
            _ => 0,
        }
    }

    /// The contents with the relocations against them applied. `base` places the
    /// section of each symbol.
    pub fn relocated(&self, index: usize, base: impl Fn(usize) -> u64) -> Result<Cow<'a, [u8]>> {
        let l = self.layout;
        let mut data = self.contents(index)?;
        if self.kind != 1 {
            return Ok(data);
        }
        for table in self
            .sections
            .iter()
            .filter(|s| matches!(s.kind, 4 | 9) && s.info as usize == index)
        {
            let links = self.sections.get(table.link as usize).ok_or(BAD)?;
            self.symbol_names(links)?;
            let addend = table.kind == 4;
            for row in table.data.chunks_exact(l.relocation(addend)) {
                let (index, code) = l.split(l.address(row, l.address_size()));
                let Some((width, relative)) = data_relocation(self.machine, l.wide, code) else {
                    continue;
                };
                let symbol = self.symbol(links, index as usize)?;
                let place = l.address(row, 0);
                let at = usize::try_from(place).map_err(|_| BAD)?;
                let Some(field) = at
                    .checked_add(width)
                    .and_then(|end| data.to_mut().get_mut(at..end))
                else {
                    continue;
                };
                let mut value = symbol.value.wrapping_add(if symbol.shndx < RESERVED {
                    base(symbol.shndx)
                } else {
                    0
                });
                value = value.wrapping_add(if addend {
                    l.signed(row, 2 * l.address_size()) as u64
                } else {
                    l.number(field)
                });
                if relative {
                    value = value.wrapping_sub(place);
                }
                l.put(field, value);
            }
        }
        Ok(data)
    }

    /// The types of the relocations against a section that `relocated` leaves alone.
    pub fn unsupported(&self, index: usize) -> Vec<u32> {
        let l = self.layout;
        let tables = self
            .sections
            .iter()
            .filter(|s| self.kind == 1 && s.info as usize == index);
        tables
            .flat_map(|table| match table.kind {
                4 => table.data.chunks_exact(l.relocation(true)),
                9 => table.data.chunks_exact(l.relocation(false)),
                _ => [].chunks_exact(1),
            })
            .map(|row| l.split(l.address(row, l.address_size())).1)
            .filter(|kind| *kind != 0 && data_relocation(self.machine, l.wide, *kind).is_none())
            .collect()
    }

    /// The debugging sections, ready for a line or name lookup by `spread` address.
    pub fn debugging(&self) -> Debugging<'_, 'a> {
        let sections = self.sections.iter().enumerate();
        Debugging {
            elf: self,
            left: Cell::new(TOTAL),
            sections: sections
                .map(|(i, s)| (i, s, bu_dwarfdump::plain(s.name)))
                .filter(|(_, s, name)| name.starts_with(b".debug_") && s.kind != 8)
                .map(|(i, _, name)| (i, name, OnceCell::new()))
                .collect(),
        }
    }

    /// The size that a compressed section promises, or zero.
    fn promised(&self, index: usize) -> u64 {
        let section = &self.sections[index];
        if section.flags & COMPRESSED != 0 {
            return compression_header(self.layout, section.data).map_or(0, |h| h.1);
        }
        gnu_compression(section.name, section.data).map_or(0, |(size, _)| size)
    }
}

/// The index of a section, its name when it is not compressed, and its contents, once something
/// has asked for them.
type Expanded<'a> = (usize, Cow<'a, [u8]>, OnceCell<Cow<'a, [u8]>>);
/// The debugging sections of a file. Each is expanded when it is asked for.
pub struct Debugging<'e, 'a> {
    elf: &'e Elf<'a>,
    /// How much may still be expanded.
    left: Cell<u64>,
    sections: Vec<Expanded<'a>>,
}
impl Debugging<'_, '_> {
    /// The contents of a section. One that cannot be read has none.
    pub fn get(&self, name: &[u8]) -> &[u8] {
        let Some((index, _, data)) = self.sections.iter().find(|(_, n, _)| **n == *name) else {
            return &[];
        };
        data.get_or_init(|| {
            let Some(left) = self.left.get().checked_sub(self.elf.promised(*index)) else {
                return Cow::default();
            };
            self.left.set(left);
            let data = self.elf.relocated(*index, |n| self.elf.spread(n));
            data.unwrap_or_default()
        })
    }
}

#[test]
fn refuse_a_section_that_expands_past_its_header() {
    let mut data = Vec::new();
    data.extend([1u32, 0].iter().flat_map(|n| n.to_le_bytes()));
    data.extend([4u64, 1].iter().flat_map(|n| n.to_le_bytes()));
    let header = data.len();
    bu_flate::encode(
        &mut &b"12345"[..],
        &mut data,
        bu_flate::Format::Zlib,
        6,
        None,
        0,
    )
    .unwrap();
    assert!(decompress(Layout::default(), &data).is_err());
    data[8] = 5;
    assert_eq!(decompress(Layout::default(), &data).unwrap(), b"12345");
    data.truncate(header - 1);
    assert!(decompress(Layout::default(), &data).is_err());
}

#[test]
fn the_debugging_sections_share_one_limit() {
    let text = [7; 1000];
    let mut stream = 1000u64.to_be_bytes().to_vec();
    stream.splice(0..0, *b"ZLIB");
    let format = bu_flate::Format::Zlib;
    bu_flate::encode(&mut &text[..], &mut stream, format, 6, None, 0).unwrap();
    let section = |name| Section {
        name,
        kind: 1,
        data: &stream,
        ..Section::default()
    };
    let mut elf = Elf::raw(&[], true);
    elf.sections = vec![section(b".zdebug_info"), section(b".zdebug_line")];
    let data = elf.debugging();
    data.left.set(1999);
    assert_eq!(data.get(b".debug_line"), text);
    // What was asked for once stays, and there is no room for the other.
    assert!(data.get(b".debug_info").is_empty());
    assert_eq!(data.get(b".debug_line"), text);
}
