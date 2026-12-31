use super::*;
use crate::kinds::relocation_name;
pub struct Relocation<'a> {
    pub offset: u64,
    pub info: u64,
    /// The number of the symbol, or zero.
    pub index: u32,
    /// The type, which `kind` names.
    pub code: u32,
    pub addend: Option<i64>,
    pub symbol: Option<Symbol<'a>>,
    pub kind: &'static str,
}
pub struct Synthetic {
    pub name: Vec<u8>,
    pub value: u64,
    pub shndx: u16,
    pub weak: bool,
}
impl Section<'_> {
    pub fn visible(&self) -> bool {
        !matches!(self.kind, 0 | 2 | 3 | 4 | 9 | 18) || self.flags & 2 != 0
    }
}
impl Symbol<'_> {
    /// Whether an Arm symbol only marks where code or data starts, and has no other use
    /// ("ELF for the Arm Architecture", and its 64-bit form, "Mapping symbols").
    pub fn mapping(&self) -> bool {
        matches!(
            self.name,
            [b'$', b'a' | b'd' | b't' | b'x'] | [b'$', b'a' | b'd' | b't' | b'x', b'.', ..]
        )
    }
    /// The section, or a reserved index, and the address. The address has no part of the low
    /// bit that marks a function as Thumb code.
    pub fn place(&self, machine: u16) -> (u16, u64) {
        let thumb = machine == 40 && matches!(self.kind(), 2 | 10);
        (self.shndx, self.value & !u64::from(thumb))
    }
    pub fn bind(&self) -> u8 {
        self.info >> 4
    }
    pub fn kind(&self) -> u8 {
        self.info & 15
    }
}
impl<'a> Elf<'a> {
    pub fn relocations(&self, s: &Section<'a>) -> Result<Vec<Relocation<'a>>> {
        let addend = match s.kind {
            4 => true,
            9 => false,
            _ => return Err(BAD),
        };
        // Many tables share one table of symbols, so each reads the symbols that it names.
        let link = self.sections.get(s.link as usize).ok_or(BAD)?;
        self.resolve(s.data, addend, |i| match s.link {
            0 => Err(BAD),
            _ => self.symbol(link, i),
        })
    }
    /// Read a table of relocations. Those of type RELA carry an addend.
    pub fn rows(
        &self,
        data: &[u8],
        rela: bool,
        symbols: &[Symbol<'a>],
    ) -> Result<Vec<Relocation<'a>>> {
        self.resolve(data, rela, |i| symbols.get(i).copied().ok_or(BAD))
    }
    fn resolve(
        &self,
        data: &[u8],
        rela: bool,
        symbol: impl Fn(usize) -> Result<Symbol<'a>>,
    ) -> Result<Vec<Relocation<'a>>> {
        let l = self.layout;
        let (n, size) = (l.relocation(rela), l.address_size());
        if !data.len().is_multiple_of(n) {
            return Err(BAD);
        }
        data.chunks_exact(n)
            .map(|r| {
                let info = l.address(r, size);
                let (index, code) = l.split(info);
                let symbol = match index {
                    0 => None,
                    index => Some(symbol(index as usize)?),
                };
                Ok(Relocation {
                    offset: l.address(r, 0),
                    info,
                    index,
                    code,
                    addend: rela.then(|| l.signed(r, 2 * size)),
                    symbol,
                    kind: relocation_name(self.machine, code),
                })
            })
            .collect()
    }
    // The loader uses PT_DYNAMIC even after all section headers have been removed.
    pub fn dynamic(&self) -> Result<Vec<(u64, u64)>> {
        let Some(data) = self
            .programs
            .iter()
            .find(|p| p.kind == 2)
            .map(|p| p.data)
            .or_else(|| self.sections.iter().find(|s| s.kind == 6).map(|s| s.data))
        else {
            return Ok(vec![]);
        };
        // A file with the debug information alone has the header without the table.
        if data.is_empty() {
            return Ok(vec![]);
        }
        let mut entries = vec![];
        let l = self.layout;
        for d in data.chunks_exact(l.dynamic()) {
            let tag = l.address(d, 0);
            entries.push((tag, l.address(d, l.address_size())));
            if tag == 0 {
                return Ok(entries);
            }
        }
        Err(BAD)
    }
    /// The entries of the procedure linkage table, named after their symbols, as
    /// nm --synthetic and objdump show them.
    pub fn synthetic(&self) -> Result<Vec<Synthetic>> {
        if !self.sections.iter().any(|s| s.kind == 11) {
            return Ok(vec![]);
        }
        if matches!(self.machine, 3 | 6 | 62) {
            return self.jumps();
        }
        let find = |name: &[u8]| self.sections.iter().position(|s| s.name == name);
        let (Some(table), Some(rows)) = (find(b".plt"), find(b".rela.plt").or(find(b".rel.plt")))
        else {
            return Ok(vec![]);
        };
        // A file of debugging data keeps the section's name, but not its rows.
        if !matches!(self.machine, 40 | 183) || !matches!(self.sections[rows].kind, 4 | 9) {
            return Ok(vec![]);
        }
        // DT_AARCH64_PAC_PLT adds two instructions to each entry. The reference keeps
        // 16-byte steps for DT_AARCH64_BTI_PLT alone.
        let signed = self.dynamic()?.iter().any(|&(tag, _)| tag == 0x7000_0003);
        let step = if signed { 24 } else { 16 };
        let plt = &self.sections[table];
        let rows = self.relocations(&self.sections[rows])?;
        let starts: Vec<u64> = if self.machine == 40 {
            self.arm_entries(plt)
        } else {
            (0..rows.len() as u64).map(|i| 32 + step * i).collect()
        };
        Ok(rows
            .iter()
            .zip(starts)
            .filter_map(|(row, start)| {
                let symbol = row.symbol?;
                Some(Synthetic {
                    name: [symbol.name, b"@plt"].concat(),
                    value: plt.addr.checked_add(start)?,
                    shndx: table as u16,
                    weak: symbol.bind() == 2,
                })
            })
            .collect())
    }
    /// Whether instructions have their low byte first, whatever the order of data is. Those of
    /// AArch64 always do, and those of 32-bit Arm if EF_ARM_BE8 says so.
    pub fn little_code(&self) -> bool {
        self.layout.little
            || self.machine == 183
            || self.machine == 40 && self.flags & 0x80_0000 != 0
    }
    /// Where the entries of a 32-bit Arm table start. The first has five words, and each
    /// other has three or four, after two Thumb instructions if Thumb code jumps to it.
    fn arm_entries(&self, plt: &Section) -> Vec<u64> {
        let l = Layout {
            little: self.little_code(),
            wide: false,
        };
        let mut starts = Vec::new();
        let mut at = 20;
        while let Some(word) = plt.data.get(at..at + 4) {
            let start = at;
            if l.half(word, 0) == 0x4778 {
                at += 4;
            }
            let Some(word) = plt.data.get(at..at + 4) else {
                break;
            };
            at += match l.word(word, 0) >> 8 {
                0xe28fc6 => 12,
                0xe28fc2 => 16,
                _ => break,
            };
            starts.push(start as u64);
        }
        starts
    }
    /// The entries of the x86 tables. Each jumps through a word that a relocation fills.
    fn jumps(&self) -> Result<Vec<Synthetic>> {
        let mut found = Vec::new();
        let names = [&b".plt"[..], b".plt.got", b".plt.sec", b".plt.bnd"];
        let dynamic = |s: &&Section| matches!(s.kind, 4 | 9) && s.flags & 2 != 0;
        let mut rows = Vec::new();
        for table in self.sections.iter().filter(dynamic) {
            rows.extend(self.relocations(table)?);
        }
        rows.sort_by_key(|r| r.offset);
        // Position-independent i386 code finds the words from this address.
        let base = self.section(b".got.plt").or(self.section(b".got"));
        let base = base.map_or(0, |s| s.addr);
        for (index, s) in self.sections.iter().enumerate() {
            let step = match s.name {
                b".plt.got" => usize::try_from(s.entsize).unwrap_or(0),
                _ => 16,
            };
            if !names.contains(&s.name) || !(8..=64).contains(&step) {
                continue;
            }
            for (i, entry) in s.data.chunks_exact(step).enumerate() {
                let value = s.addr.wrapping_add((i * step) as u64);
                let Some(jump) = entry
                    .windows(2)
                    .position(|w| matches!(w, [0xff, 0x25 | 0xa3]))
                else {
                    continue;
                };
                // endbr, bnd, and nothing else may come before it.
                let Some(word) = entry.get(jump + 2..jump + 6).filter(|_| jump <= 5) else {
                    continue;
                };
                let offset = i64::from(self.layout.word(word, 0) as i32) as u64;
                let mut target = match (self.machine, entry[jump + 1]) {
                    (62, 0x25) => value.wrapping_add(jump as u64 + 6).wrapping_add(offset),
                    (_, 0x25) => offset,
                    _ => base.wrapping_add(offset),
                };
                if !self.layout.wide {
                    target &= u64::from(u32::MAX);
                }
                let Ok(row) = rows.binary_search_by_key(&target, |r| r.offset) else {
                    continue;
                };
                let (name, weak) = match &rows[row].symbol {
                    Some(s) => (s.name.to_vec(), s.bind() == 2),
                    None => {
                        let to = rows[row].addend.unwrap_or(0);
                        (format!("*ABS*+{to:#x}").into_bytes(), false)
                    }
                };
                found.push(Synthetic {
                    name: [&name, &b"@plt"[..]].concat(),
                    value,
                    shndx: index as u16,
                    weak,
                });
            }
        }
        Ok(found)
    }
    /// The part of the file that is loaded at an address, up to the end of its segment,
    /// and its offset.
    pub fn image(&self, address: u64) -> Option<(u64, &'a [u8])> {
        self.programs.iter().filter(|p| p.kind == 1).find_map(|p| {
            let at = address.checked_sub(p.addr)?;
            let data = p.data.get(usize::try_from(at).ok()?..)?;
            (!data.is_empty()).then_some((p.offset + at, data))
        })
    }
    /// The lengths of the chains of DT_HASH and of DT_GNU_HASH, which is the one marked.
    pub fn hash_chains(&self) -> Result<Vec<(bool, Vec<usize>)>> {
        let entries = self.dynamic()?;
        let mut tables = Vec::new();
        for (tag, address) in entries {
            match tag {
                4 => tables.push((
                    false,
                    self.image(address)
                        .and_then(|(_, d)| chains(self.layout, d)),
                )),
                0x6ffffef5 => tables.push((
                    true,
                    self.image(address)
                        .and_then(|(_, d)| gnu_chains(self.layout, d)),
                )),
                _ => {}
            }
        }
        tables.sort_by_key(|(gnu, _)| *gnu);
        tables
            .into_iter()
            .map(|(gnu, table)| Ok((gnu, table.ok_or("invalid symbol hash table")?.0)))
            .collect()
    }
    /// The symbols that the dynamic linker sees, which need no section headers.
    pub fn dynamic_symbols(&self) -> Result<Option<Vec<Symbol<'a>>>> {
        if let Some(table) = self.sections.iter().find(|s| s.kind == 11) {
            return self.symbols(table).map(Some);
        }
        let entries = self.dynamic()?;
        let find = |tag| {
            let address = entries.iter().find(|e| e.0 == tag)?.1;
            self.image(address).map(|(_, data)| data)
        };
        let Some(table) = find(6) else {
            return Ok(None);
        };
        // Only the hash tables tell how many symbols there are.
        let count = match (find(4), find(0x6ffffef5)) {
            (Some(hash), _) => chains(self.layout, hash).map(|t| t.1),
            (_, Some(hash)) => gnu_chains(self.layout, hash).map(|t| t.1),
            _ => return Ok(None),
        };
        let l = self.layout;
        let size = count.and_then(|n| n.checked_mul(l.symbol())).ok_or(BAD)?;
        read_symbols(l, table.get(..size).ok_or(BAD)?, self.dynstr(&entries)?).map(Some)
    }
    pub fn dynstr(&self, entries: &[(u64, u64)]) -> Result<&'a [u8]> {
        let val = |k| entries.iter().find(|e| e.0 == k).map(|e| e.1).ok_or(BAD);
        let addr = val(5)?;
        for p in self.programs.iter().filter(|p| p.kind == 1) {
            if let Some(off) = addr.checked_sub(p.addr) {
                if off < p.filesz {
                    return region(p.data, off, val(10)?);
                }
            }
        }
        self.section(b".dynstr").map(|s| s.data).ok_or(BAD)
    }
    pub fn section_name(&self, index: u16) -> &'a [u8] {
        match index {
            0 => b"*UND*",
            0xfff1 => b"*ABS*",
            0xfff2 => b"*COM*",
            _ => self
                .sections
                .get(index as usize)
                .map_or(b"*unknown*", |s| s.name),
        }
    }
}
/// The chain lengths and the symbol count of a hash table. System V gABI, "Hash Table".
fn chains(l: Layout, data: &[u8]) -> Option<(Vec<usize>, usize)> {
    let at = |i: usize| Some(l.word(data.get(i * 4..i * 4 + 4)?, 0) as usize);
    let (buckets, symbols) = (at(0)?, at(1)?);
    data.get(..(2 + buckets + symbols).checked_mul(4)?)?;
    let mut lengths = Vec::new();
    // Each symbol is in one chain, so all chains together are no longer than the table.
    let mut left = symbols;
    for bucket in 0..buckets {
        let (mut index, mut length) = (at(2 + bucket)?, 0);
        while index != 0 {
            length += 1;
            left = left.checked_sub(1)?;
            if index >= symbols {
                return None;
            }
            index = at(2 + buckets + index)?;
        }
        lengths.push(length);
    }
    Some((lengths, symbols))
}
/// The same for DT_GNU_HASH: a header of four words, a filter of words the size of an address, the
/// buckets, and the hashes, of which the last in each chain has its low bit set.
fn gnu_chains(l: Layout, data: &[u8]) -> Option<(Vec<usize>, usize)> {
    let at = |i: usize| Some(l.word(data.get(i.checked_mul(4)?..)?.get(..4)?, 0) as usize);
    let (buckets, first, filter) = (at(0)?, at(1)?, at(2)?);
    let start = 4 + filter.checked_mul(l.address_size() / 4)?;
    data.get(..start.checked_add(buckets)?.checked_mul(4)?)?;
    let (mut lengths, mut end) = (Vec::new(), first);
    // Each hash is in one chain.
    let mut left = data.len() / 4;
    for bucket in 0..buckets {
        let index = at(start + bucket)?;
        let mut length = 0;
        if index != 0 {
            let chain = start + buckets + index.checked_sub(first)?;
            while at(chain + length)? & 1 == 0 {
                length += 1;
            }
            length += 1;
            left = left.checked_sub(length)?;
            end = end.max(index + length);
        }
        lengths.push(length);
    }
    Some((lengths, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_chains_are_no_longer_than_the_table() {
        let table = |words: &[u32]| {
            let bytes: Vec<u8> = words.iter().flat_map(|n| n.to_le_bytes()).collect();
            chains(Layout::default(), &bytes).map(|t| t.0)
        };
        assert_eq!(table(&[2, 4, 1, 3, 0, 2, 0, 0]), Some(vec![2, 1]));
        // Both chains have the same symbols.
        assert_eq!(table(&[2, 4, 1, 1, 0, 2, 3, 0]), None);
    }

    #[test]
    fn static_rela_requires_zero_symbol_without_link() {
        let elf = Elf {
            bytes: &[],
            layout: Layout::default(),
            kind: 2,
            machine: 183,
            flags: 0,
            entry: 0,
            shoff: 0,
            phoff: 0,
            shstrndx: 0,
            sections: vec![Section::default()],
            programs: vec![],
            bases: vec![],
        };
        let mut row = [0; 24];
        row[8..12].copy_from_slice(&1032u32.to_le_bytes());
        let section = Section {
            kind: 4,
            data: &row,
            ..Section::default()
        };
        let rows = elf.relocations(&section).unwrap();
        assert_eq!(rows[0].kind, "R_AARCH64_IRELATIVE");
        assert!(rows[0].symbol.is_none());
        row[12] = 1;
        assert!(elf
            .relocations(&Section {
                kind: 4,
                data: &row,
                ..Section::default()
            })
            .is_err());
    }
}
