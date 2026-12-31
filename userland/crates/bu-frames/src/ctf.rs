//! CTF version 3 dictionaries and archives, in either byte order.
use super::{word, Ctf, Error, Result, Symbol, Tool, Write};
use std::borrow::Cow;
use std::cell::Cell;

mod types;
use types::{Type, Types};

const BAD: Error = Error::Format("File data structure corruption detected.");
const MAGIC: Error = Error::Format("Buffer does not contain CTF data.");
const MISSING: Error = Error::Format("Name not found in CTF archive.");
const INFLATE: Error = Error::Format("Failed to decompress CTF data.");

// CTF format, archive header magic and high bit for external strings or child IDs.
const ARCHIVE: u64 = 0x8b47f2a4d7623eeb;
const HIGH: u32 = 1 << 31;
const HEADER: usize = 52;

fn string(b: &[u8], off: usize) -> Result<&[u8]> {
    let s = b.get(off..).ok_or(BAD)?;
    let len = s.iter().position(|&x| x == 0).ok_or(BAD)?;
    Ok(&s[..len])
}

fn long(b: &[u8], i: usize, big: bool) -> Result<usize> {
    let a = *b.get(i..).and_then(|v| v.first_chunk::<8>()).ok_or(BAD)?;
    let n = if big {
        u64::from_be_bytes(a)
    } else {
        u64::from_le_bytes(a)
    };
    n.try_into().map_err(|_| BAD)
}

struct Member<'a> {
    name: &'a [u8],
    data: &'a [u8],
}

fn members(data: &[u8]) -> Result<Vec<Member<'_>>> {
    let big = data.starts_with(&ARCHIVE.to_be_bytes());
    if !big && !data.starts_with(&ARCHIVE.to_le_bytes()) {
        return Ok(vec![Member {
            name: b".ctf",
            data,
        }]);
    }
    // CTF archive, 64-bit directory offsets relative to the two tables.
    let count = long(data, 16, big)?;
    let names = data.get(long(data, 24, big)?..).ok_or(BAD)?;
    let records = data.get(long(data, 32, big)?..).ok_or(BAD)?;
    let dir = data
        .get(40..)
        .and_then(|d| d.get(..count.checked_mul(16)?))
        .ok_or(BAD)?;
    let mut result = Vec::new();
    let mut remaining = data.len();
    for entry in dir.chunks_exact(16) {
        let name = string(names, long(entry, 0, big)?)?;
        let record = records.get(long(entry, 8, big)?..).ok_or(BAD)?;
        let len = long(record, 0, big)?;
        remaining = remaining
            .checked_sub(len)
            .and_then(|n| n.checked_sub(name.len()))
            .ok_or(BAD)?;
        result.push(Member {
            name,
            data: record.get(8..len).ok_or(BAD)?,
        });
    }
    Ok(result)
}

/// The header and the body of a dictionary, with the low byte of each word first.
struct Whole<'a> {
    header: Cow<'a, [u8]>,
    body: Cow<'a, [u8]>,
    /// The words had their high byte first.
    big: bool,
}
impl<'a> Whole<'a> {
    fn read(data: &'a [u8]) -> Result<Self> {
        let header = data.get(..HEADER).ok_or(MAGIC)?;
        if !header.starts_with(&[0xdf, 0xf2]) {
            return Ok(Self {
                header: header.into(),
                body: body(header, data)?,
                big: false,
            });
        }
        let turn = |part: &mut [u8]| part.chunks_exact_mut(4).for_each(<[u8]>::reverse);
        let mut own = header.to_vec();
        own[..2].reverse();
        turn(&mut own[4..]);
        let mut body = body(&own, data)?.into_owned();
        let strings = word(&own, 44) as usize;
        turn(body.get_mut(..strings).ok_or(BAD)?);
        Ok(Self {
            header: own.into(),
            body: body.into(),
            big: true,
        })
    }
}

// Keep the stored flags even when the dictionary body needs inflating.
fn body<'a>(h: &[u8], data: &'a [u8]) -> Result<Cow<'a, [u8]>> {
    let b = &data[HEADER..];
    // CTF format, preamble. The on-disk version number for v3 is 4.
    if !h.starts_with(&[0xf2, 0xdf]) || h[2] < 4 {
        return Err(MAGIC);
    }
    if h[2] > 4 {
        return Err(Error::Format("CTF dict version is too new for libctf."));
    }
    if h[3] > 15 {
        return Err(Error::Format(
            "CTF header contains flags unknown to libctf.",
        ));
    }
    let len = (word(h, 44) as usize)
        .checked_add(word(h, 48) as usize)
        .ok_or(BAD)?;
    if h[3] & 1 == 0 {
        return Ok(Cow::Borrowed(b.get(..len).ok_or(BAD)?));
    }
    // A fixed output slice limits expansion even with a forged string size.
    // RFC 1951 matches produce at most 258 bytes from two code bits.
    if len > 128 * 1024 * 1024 || len > b.len().saturating_mul(1032) {
        return Err(INFLATE);
    }
    let mut buf = vec![0; len];
    let mut out = buf.as_mut_slice();
    let mut work = bu_flate::Work::limited(65536 + 16 * (len as u64));
    bu_flate::decode(&mut &b[..], &mut out, bu_flate::Format::Zlib, &mut work)
        .map_err(|_| INFLATE)?;
    if !out.is_empty() {
        return Err(INFLATE);
    }
    Ok(Cow::Owned(buf))
}

// CTF format, section offsets in the v3 header.
const SECTIONS: [&str; 8] = [
    "Label",
    "Data object",
    "Function info",
    "Object index",
    "Function index",
    "Variable",
    "Type",
    "String",
];

struct Dict<'a> {
    h: &'a [u8],
    parts: [&'a [u8]; 8],
    external: &'a [u8],
    types: Vec<Type<'a>>,
    base: u32,
    big: bool,
}

impl<'a> Dict<'a> {
    fn parse(whole: &'a Whole, external: &'a [u8]) -> Result<Self> {
        let (h, b) = (&*whole.header, &*whole.body);
        let mut parts: [&[u8]; 8] = [&[]; 8];
        let mut end = b.len();
        for i in (0..8).rev() {
            let start = word(h, 16 + 4 * i) as usize;
            let part = b.get(start..end).ok_or(BAD)?;
            if i != 7 && part.len() % 4 != 0 || matches!(i, 0 | 5) && part.len() % 8 != 0 {
                return Err(BAD);
            }
            parts[i] = part;
            end = start;
        }
        let base = if word(h, 8) == 0 { 0 } else { HIGH };
        let types = types::parse(parts[6])?;
        Ok(Self {
            h,
            parts,
            external,
            types,
            base,
            big: whole.big,
        })
    }

    fn name(&self, id: u32) -> Result<&'a [u8]> {
        let table = if id & HIGH != 0 {
            self.external
        } else {
            self.parts[7]
        };
        string(table, (id & !HIGH) as usize)
    }

    fn header(&self, out: &mut dyn Write) -> Result<()> {
        writeln!(
            out,
            "\n  Header:\n    Magic number: 0xdff2\n    Version: 4 (CTF_VERSION_3)"
        )?;
        let flags = self.h[3];
        if flags != 0 {
            // CTF v3 preamble flag bits, in display order.
            let names = [
                "CTF_F_COMPRESS",
                "CTF_F_NEWFUNCINFO",
                "CTF_F_IDXSORTED",
                "CTF_F_DYNSTR",
            ];
            let set = names
                .iter()
                .enumerate()
                .filter_map(|(i, &s)| (flags & (1 << i) != 0).then_some(s))
                .collect::<Vec<_>>();
            writeln!(out, "    Flags: {flags:#x} ({})", set.join(", "))?;
        }
        for (offset, title) in [
            (4, "Parent label"),
            (8, "Parent name"),
            (12, "Compilation unit name"),
        ] {
            let id = word(self.h, offset);
            if id != 0 {
                write!(out, "    {title}: ")?;
                out.write_all(self.name(id)?)?;
                writeln!(out)?;
            }
        }
        for (i, title) in SECTIONS.iter().enumerate() {
            let start = word(self.h, 16 + i * 4) as u64;
            // Both tools include an additional terminator in the string range.
            let size = self.parts[i].len() as u64 + u64::from(i == 7);
            if size != 0 {
                writeln!(
                    out,
                    "    {title} section:\t{start:#x} -- {:#x} ({size:#x} bytes)",
                    start + size - 1
                )?;
            }
        }
        Ok(())
    }

    fn report(
        &self,
        parent: Option<&Dict>,
        symbols: &[Symbol],
        work: &Cell<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.header(out)?;
        let types = Types {
            dict: self,
            parent,
            work,
        };
        writeln!(out, "\n  Labels:")?;
        for pair in self.parts[0].chunks_exact(8) {
            types.named(self.name(word(pair, 0))?, word(pair, 4), out)?;
        }
        for (kind, title) in [(1, "Data"), (2, "Function")] {
            writeln!(out, "\n  {title} objects:")?;
            let index = self.parts[kind + 2];
            let mut names = index.chunks_exact(4);
            // Unindexed tables follow defined STT_OBJECT or STT_FUNC symbols
            // (ELF gABI, symbol table). Zero type IDs still consume a slot.
            let mut syms = symbols
                .iter()
                .filter(|s| s.kind == kind as u8 && s.name != 0 && s.defined);
            for slot in self.parts[kind].chunks_exact(4) {
                let id = word(slot, 0);
                let name = if !index.is_empty() {
                    self.name(word(names.next().ok_or(BAD)?, 0))?
                } else if let Some(sym) = syms.next() {
                    string(self.external, sym.name as usize)?
                } else {
                    break;
                };
                if id != 0 {
                    types.named(name, id, out)?;
                }
            }
        }
        writeln!(out, "\n  Variables:")?;
        for pair in self.parts[5].chunks_exact(8) {
            types.named(self.name(word(pair, 0))?, word(pair, 4), out)?;
        }
        writeln!(out, "\n  Types:")?;
        for i in 0..self.types.len() {
            types.dump(self.base | (i as u32 + 1), out)?;
        }
        writeln!(out, "\n  Strings:")?;
        let mut offset = 0;
        while offset < self.parts[7].len() {
            let value = string(self.parts[7], offset)?;
            write!(out, "    {offset:#x}: ")?;
            out.write_all(value)?;
            writeln!(out)?;
            offset += value.len() + 1;
        }
        Ok(())
    }
}

pub(super) fn dump(section: &Ctf, tool: Tool, out: &mut dyn Write) -> Result<()> {
    if section.data.is_empty() && tool == Tool::Readelf {
        out.write_all(b"Section '")?;
        out.write_all(section.name)?;
        writeln!(out, "' has no data to dump.")?;
        return Ok(());
    }
    let files = members(section.data)?;
    let selected = section.parent.unwrap_or(b".ctf");
    let parent = files.iter().find(|m| m.name == selected).ok_or(MISSING)?;
    let external = section.strings.unwrap_or_default();
    let symbols = &section.symbols[..];
    let whole = Whole::read(parent.data)?;
    let root = Dict::parse(&whole, external)?;
    match tool {
        Tool::Objdump => {
            out.write_all(b"Contents of CTF section ")?;
            out.write_all(section.name)?;
            writeln!(out, ":")?;
        }
        Tool::Readelf => {
            out.write_all(b"\nDump of CTF section '")?;
            out.write_all(section.name)?;
            writeln!(out, "':")?;
        }
    }
    // Bound repeated traversal of the same subgraphs across the archive.
    let work = Cell::new(section.data.len().saturating_mul(512).saturating_add(65536));
    for m in &files {
        if m.name != b".ctf" {
            out.write_all(b"\nCTF archive member: ")?;
            out.write_all(m.name)?;
            writeln!(out, ":")?;
        }
        if std::ptr::eq(m, parent) {
            root.report(None, symbols, &work, out)?;
        } else {
            let whole = Whole::read(m.data)?;
            let child = Dict::parse(&whole, external)?;
            child.report(Some(&root), symbols, &work, out)?;
        }
    }
    Ok(())
}
