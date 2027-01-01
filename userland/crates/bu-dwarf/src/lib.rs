//! DWARF 5 §6.2 line tables, §3.3 subprograms, and §2.17 ranges.
#![forbid(unsafe_code)]
#[cfg(test)]
mod tests;

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap};

/// What is left to read, and whether the numbers start with their high byte.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8], bool);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (data, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(data)
    }
    fn num(&mut self, n: usize) -> Option<u64> {
        let mut bytes = [0; 8];
        let data = self.take(n)?;
        if self.1 {
            bytes[8usize.checked_sub(n)?..].copy_from_slice(data);
            return Some(u64::from_be_bytes(bytes));
        }
        bytes.get_mut(..n)?.copy_from_slice(data);
        Some(u64::from_le_bytes(bytes))
    }
    fn string(&mut self) -> Option<&'a [u8]> {
        let n = self.0.iter().position(|&x| x == 0)?;
        Some(&self.take(n + 1)?[..n])
    }
    fn leb(&mut self, signed: bool) -> Option<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let b = self.num(1)?;
            if shift == 63 && b > 1 && !(signed && b == 127) {
                return None;
            }
            value |= (b & 127) << shift;
            if b & 128 == 0 {
                if signed && b & 64 != 0 && shift < 57 {
                    value |= u64::MAX << (shift + 7)
                }
                return Some(value);
            }
        }
        None
    }
    fn uleb(&mut self) -> Option<u64> {
        self.leb(false)
    }
    fn unit(&mut self) -> Option<(Self, usize)> {
        let size = self.num(4)?;
        let (n, width) = if size == u32::MAX as u64 {
            (self.num(8)?, 8)
        } else {
            (size, 4)
        };
        Some((Self(self.take(n as usize)?, self.1), width))
    }

    // DWARF 5 §7.5.4. Consume the entire form even for unneeded attributes.
    fn value(
        &mut self,
        form: u64,
        width: usize,
        address: usize,
        strings: &Strings<'a>,
    ) -> Option<(u64, &'a [u8])> {
        let n = match form {
            1 => self.num(address)?,
            3 | 4 | 9 | 10 | 24 => {
                let len = match form {
                    3 => self.num(2)?,
                    4 => self.num(4)?,
                    10 => self.num(1)?,
                    _ => self.uleb()?,
                };
                return Some((len, self.take(len as usize)?));
            }
            // Strings and addresses that the unit numbers, in tables of their own.
            26 | 37..=40 | 0x1f02 => {
                let i = match form {
                    26 | 0x1f02 => self.uleb()?,
                    _ => self.num(form as usize - 36)?,
                };
                return Some((i, strings.numbered(i, width).unwrap_or(b"")));
            }
            27 | 41..=44 | 0x1f01 => {
                let i = match form {
                    27 | 0x1f01 => self.uleb()?,
                    _ => self.num(form as usize - 40)?,
                };
                strings.address(i, address).unwrap_or(0)
            }
            5 | 18 => self.num(2)?,
            6 | 19 | 28 => self.num(4)?,
            7 | 20 | 32 | 36 => self.num(8)?,
            8 => return Some((0, self.string()?)),
            11 | 12 | 17 => self.num(1)?,
            13 => self.leb(true)?,
            14 | 31 => {
                let i = self.num(width)?;
                let source = if form == 14 {
                    strings.debug
                } else {
                    strings.lines
                };
                return Some((i, Reader(source.get(i as usize..)?, false).string()?));
            }
            15 | 21 | 34 | 35 => self.uleb()?,
            16 | 23 | 29 | 0x1f20 | 0x1f21 => self.num(width)?,
            25 => 1,
            30 => {
                self.take(16)?;
                0
            }
            _ => return None,
        };
        Some((n, b""))
    }
}

/// The tables that a unit's values lead to, and where the unit's part of each starts.
#[derive(Clone, Copy)]
struct Strings<'a> {
    debug: &'a [u8],
    lines: &'a [u8],
    offsets: &'a [u8],
    addresses: &'a [u8],
    big: bool,
    first_offset: u64,
    first_address: u64,
}
impl<'a> Strings<'a> {
    fn entry(&self, table: &'a [u8], first: u64, i: u64, width: usize) -> Option<u64> {
        let at = first.checked_add(i.checked_mul(width as u64)?)?;
        Reader(table.get(usize::try_from(at).ok()?..)?, self.big).num(width)
    }
    fn numbered(&self, i: u64, width: usize) -> Option<&'a [u8]> {
        let at = self.entry(self.offsets, self.first_offset, i, width)?;
        Reader(self.debug.get(usize::try_from(at).ok()?..)?, false).string()
    }
    fn address(&self, i: u64, width: usize) -> Option<u64> {
        self.entry(self.addresses, self.first_address, i, width)
    }
}
/// The sections that list the ranges of what is not in one piece.
#[derive(Clone, Copy)]
struct Ranges<'a> {
    old: &'a [u8],
    new: &'a [u8],
}
/// DWARF 5 §2.17.3 and §7.25, and DWARF 4 §2.17.3.
fn ranges(
    data: &[u8],
    at: u64,
    modern: bool,
    address: usize,
    mut base: u64,
    strings: &Strings,
) -> Option<Vec<(u64, u64)>> {
    let mut r = Reader(data.get(usize::try_from(at).ok()?..)?, strings.big);
    let mut out = vec![];
    let lookup = |i| strings.address(i, address);
    loop {
        let (lo, hi) = if modern {
            match r.num(1)? {
                0 => break,
                1 => {
                    base = lookup(r.uleb()?)?;
                    continue;
                }
                2 => (lookup(r.uleb()?)?, lookup(r.uleb()?)?),
                3 => {
                    let lo = lookup(r.uleb()?)?;
                    (lo, lo.checked_add(r.uleb()?)?)
                }
                4 => (base.wrapping_add(r.uleb()?), base.wrapping_add(r.uleb()?)),
                5 => {
                    base = r.num(address)?;
                    continue;
                }
                6 => (r.num(address)?, r.num(address)?),
                7 => {
                    let lo = r.num(address)?;
                    (lo, lo.checked_add(r.uleb()?)?)
                }
                _ => return None,
            }
        } else {
            let (lo, hi) = (r.num(address)?, r.num(address)?);
            if (lo, hi) == (0, 0) {
                break;
            }
            if lo == u64::MAX >> (64 - 8 * address) {
                base = hi;
                continue;
            }
            (base.wrapping_add(lo), base.wrapping_add(hi))
        };
        if lo < hi {
            out.push((lo, hi));
        }
    }
    Some(out)
}
struct Source<'a> {
    name: &'a [u8],
    directory: usize,
}
/// The lines of a unit.
struct Lines<'a> {
    directories: Vec<Source<'a>>,
    files: Vec<Source<'a>>,
    rows: Vec<Row>,
}
/// What the entries of a unit tell.
#[derive(Default)]
struct Entries<'a> {
    functions: Vec<Function<'a>>,
    /// The variables that have one fixed address, which `lo` holds.
    variables: Vec<Function<'a>>,
    base: &'a [u8],
}
/// A unit of the line table. Its rows and its entries are kept once an address leads to it: most
/// calls ask for a few of the addresses of a large program.
struct Unit<'a> {
    data: Reader<'a>,
    width: usize,
    /// Where its rows are, in order, each end at least that of the one before.
    spans: Vec<(u64, u64)>,
    lines: OnceCell<Option<Lines<'a>>>,
    entries: OnceCell<Entries<'a>>,
}
struct Row {
    lo: u64,
    hi: u64,
    file: usize,
    line: i64,
    discriminator: u64,
}

#[derive(Default)]
struct Function<'a> {
    lo: u64,
    hi: u64,
    /// The parts of a function that is not in one piece.
    parts: Vec<(u64, u64)>,
    name: &'a [u8],
    /// The name is that of the source, and not that of a symbol.
    plain: bool,
    call_file: usize,
    call_line: u64,
    file: usize,
    line: u64,
    origin: u64,
    inline: bool,
}

impl Function<'_> {
    fn holds(&self, pc: u64) -> bool {
        if self.parts.is_empty() {
            return self.lo <= pc && pc < self.hi;
        }
        self.parts.iter().any(|&(lo, hi)| lo <= pc && pc < hi)
    }
    fn size(&self) -> u64 {
        if self.parts.is_empty() {
            return self.hi - self.lo;
        }
        self.parts
            .iter()
            .fold(0, |n, (lo, hi)| n.saturating_add(hi - lo))
    }
}

fn sources<'a>(
    header: &mut Reader<'a>,
    width: usize,
    strings: &Strings<'a>,
    v5: bool,
    files: bool,
) -> Option<Vec<Source<'a>>> {
    let mut entries = vec![];
    if v5 {
        let mut fields = vec![];
        for _ in 0..header.num(1)? {
            fields.push((header.uleb()?, header.uleb()?))
        }
        let count = header.uleb()?;
        if count > header.0.len() as u64 {
            return None;
        }
        for _ in 0..count {
            let (mut directory, mut name) = (0, None);
            for &(kind, form) in &fields {
                let (value, path) = header.value(form, width, 8, strings)?;
                match kind {
                    1 => name = Some(path),
                    2 => directory = value as usize,
                    _ => {}
                }
            }
            entries.push(Source {
                name: name?,
                directory,
            });
        }
    } else {
        entries.push(Source {
            name: b"",
            directory: 0,
        });
        loop {
            let name = header.string()?;
            if name.is_empty() {
                break;
            }
            let mut directory = 0;
            if files {
                directory = header.uleb()? as usize;
                header.uleb()?;
                header.uleb()?;
            }
            entries.push(Source { name, directory });
        }
    }
    Some(entries)
}

/// The lines of a unit. With `joined`, rows that follow each other become one.
fn line_unit<'a>(
    mut data: Reader<'a>,
    width: usize,
    strings: &Strings<'a>,
    joined: bool,
) -> Option<Lines<'a>> {
    let version = data.num(2)?;
    if !(2..=5).contains(&version) {
        return None;
    }
    // Neither the address size nor the segment size is needed: the operand of each
    // address has a length.
    if version == 5 {
        data.take(2)?;
    }
    let len = data.num(width)?;
    let mut h = Reader(data.take(len as usize)?, data.1);
    let step = h.num(1)?;
    if version >= 4 && h.num(1)? != 1 {
        return None;
    }
    h.num(1)?;
    let base = h.num(1)? as i8 as i64;
    let range = h.num(1)?;
    let first = h.num(1)?;
    if range == 0 || first == 0 {
        return None;
    }
    let lengths = h.take(first as usize - 1)?;
    let directories = sources(&mut h, width, strings, version == 5, false)?;
    let mut files = sources(&mut h, width, strings, version == 5, true)?;
    let mut rows: Vec<Row> = vec![];
    let mut previous: Option<Row> = None;
    let (mut pc, mut file, mut line, mut discriminator) = (0u64, 1usize, 1i64, 0);
    while !data.0.is_empty() {
        let op = data.num(1)?;
        let mut end = false;
        match op {
            n if n >= first => {
                let adjusted = n - first;
                pc = pc.checked_add(step * (adjusted / range))?;
                line = line.checked_add(base + (adjusted % range) as i64)?;
            }
            0 => {
                let len = data.uleb()?;
                let mut ext = Reader(data.take(len as usize)?, data.1);
                match ext.num(1)? {
                    1 => end = true,
                    2 => {
                        pc = ext.num(ext.0.len())?;
                        continue;
                    }
                    3 => {
                        files.push(Source {
                            name: ext.string()?,
                            directory: ext.uleb()? as usize,
                        });
                        continue;
                    }
                    4 => {
                        discriminator = ext.uleb()?;
                        continue;
                    }
                    _ => continue,
                }
            }
            1 => {}
            2 => {
                pc = pc.checked_add(step.checked_mul(data.uleb()?)?)?;
                continue;
            }
            3 => {
                line = line.checked_add(data.leb(true)? as i64)?;
                continue;
            }
            4 => {
                file = data.uleb()? as usize;
                continue;
            }
            8 => {
                pc = pc.checked_add(step * ((255 - first) / range))?;
                continue;
            }
            9 => {
                pc = pc.checked_add(data.num(2)?)?;
                continue;
            }
            _ => {
                for _ in 0..lengths[op as usize - 1] {
                    data.uleb()?;
                }
                continue;
            }
        }
        if let Some(mut row) = previous.take() {
            if pc > row.lo {
                row.hi = pc;
                match rows.last_mut().filter(|last| joined && last.hi == row.lo) {
                    Some(last) => last.hi = pc,
                    None => rows.push(row),
                }
            }
        }
        if end {
            pc = 0;
            file = 1;
            line = 1
        } else {
            previous = Some(Row {
                lo: pc,
                hi: pc,
                file,
                line,
                discriminator,
            })
        }
        discriminator = 0;
    }
    rows.sort_by_key(|row| row.lo);
    Some(Lines {
        directories,
        files,
        rows,
    })
}

/// What the head of a unit of entries says.
struct Head<'a> {
    version: u64,
    address: usize,
    /// The kinds of its entries.
    table: Reader<'a>,
    data: Reader<'a>,
}
impl<'a> Head<'a> {
    fn read(mut data: Reader<'a>, width: usize, abbrev: &'a [u8]) -> Option<Self> {
        let version = data.num(2)?;
        let (address, offset) = if version == 5 {
            let kind = data.num(1)?;
            let head = (data.num(1)? as usize, data.num(width)?);
            match kind {
                1 | 3 => {}
                // The ID of the file that holds the rest.
                4 => {
                    data.take(8)?;
                }
                _ => return None,
            }
            head
        } else {
            let off = data.num(width)?;
            (data.num(1)? as usize, off)
        };
        Some(Self {
            version,
            address,
            table: Reader(abbrev.get(offset as usize..)?, data.1),
            data,
        })
    }
    /// The line table that the first entry names.
    fn line_table(mut self, width: usize, strings: &Strings<'a>) -> Option<usize> {
        let code = loop {
            let code = self.data.uleb()?;
            if code != 0 {
                break code;
            }
        };
        let (_, attrs) = loop {
            let found = self.table.uleb().filter(|n| *n != 0)?;
            let kind = kind(&mut self.table)?;
            if found == code {
                break kind;
            }
        };
        for (key, form, _) in attrs {
            if form == 33 {
                continue;
            }
            let (value, _) = self.data.value(form, width, self.address, strings)?;
            if key == 16 {
                return Some(value as usize);
            }
        }
        None
    }
}
/// The name of an attribute, its form, and the value that stands with the form.
type Attribute = (u64, u64, u64);
/// A kind of entry of a table, after its code: its tag, and its attributes.
fn kind(table: &mut Reader) -> Option<(u64, Vec<Attribute>)> {
    let tag = table.uleb()?;
    table.num(1)?;
    let mut attrs = vec![];
    loop {
        let (key, form) = (table.uleb()?, table.uleb()?);
        if key == 0 {
            return Some((tag, attrs));
        }
        attrs.push((key, form, if form == 33 { table.leb(true)? } else { 0 }));
    }
}

/// The entries of the unit at `data`, whose lines are at `home`.
fn info_unit<'a>(
    data: Reader<'a>,
    width: usize,
    abbrev: &'a [u8],
    lists: Ranges,
    strings: &Strings<'a>,
    home: usize,
) -> Option<Entries<'a>> {
    let size = data.0.len() + if width == 4 { 4 } else { 12 };
    let Head {
        version,
        address,
        mut table,
        mut data,
    } = Head::read(data, width, abbrev)?;
    let mut codes = BTreeMap::new();
    loop {
        let code = table.uleb()?;
        if code == 0 {
            break;
        }
        codes.insert(code, kind(&mut table)?);
    }
    let mut names = BTreeMap::new();
    let mut functions = vec![];
    let mut variables = vec![];
    let mut line_table = None;
    let mut base = b"".as_slice();
    let mut simple = false;
    // The tables that the first entry names serve its own attributes too.
    let mut strings = *strings;
    let (mut first_range, mut low) = (0, 0);
    let mut first = data;
    if let Some((_, attrs)) = first.uleb().and_then(|code| codes.get(&code)) {
        for &(key, form, _) in attrs.iter().filter(|a| a.1 != 33) {
            let (value, _) = first.value(form, width, address, &strings)?;
            match key {
                0x72 => strings.first_offset = value,
                0x73 | 0x2133 => strings.first_address = value,
                0x74 | 0x2132 => first_range = value,
                _ => {}
            }
        }
    }
    while !data.0.is_empty() {
        let cursor = data.0.len();
        let code = data.uleb()?;
        if code == 0 {
            continue;
        }
        let (tag, attrs) = codes.get(&code)?;
        let mut function = Function {
            inline: *tag == 29,
            ..Function::default()
        };
        let mut relative = false;
        let mut fixed = false;
        for &(key, form, constant) in attrs {
            let (value, text) = if form == 33 {
                (constant, b"".as_slice())
            } else {
                data.value(form, width, address, &strings)?
            };
            match key {
                3 if function.name.is_empty() => (function.name, function.plain) = (text, !simple),
                110 | 0x2007 => (function.name, function.plain) = (text, false),
                // The names of C, Cobol, Fortran, Pascal, PL/I, and UPC are those of symbols.
                0x13 if matches!(tag, 17 | 0x4a) => {
                    simple = matches!(
                        value,
                        1 | 2 | 5 | 6 | 7 | 9 | 12 | 15 | 18 | 29 | 44 | 45 | 49 | 62 | 63
                    )
                }
                16 if matches!(tag, 17 | 0x4a) => line_table = Some(value as usize),
                17 => {
                    function.lo = value;
                    if matches!(tag, 17 | 0x4a) {
                        low = value
                    }
                }
                // DW_AT_ranges, of a function or a call that is in more than one place.
                0x55 if matches!(tag, 29 | 46) => {
                    let modern = version == 5;
                    let list = if modern { lists.new } else { lists.old };
                    // DW_FORM_rnglistx counts in a table of offsets.
                    let at = if form == 35 {
                        let offset = strings.entry(list, first_range, value, width)?;
                        first_range.checked_add(offset)?
                    } else {
                        value
                    };
                    function.parts =
                        ranges(list, at, modern, address, low, &strings).unwrap_or_default();
                }
                18 => {
                    function.hi = value;
                    relative = !matches!(form, 1 | 27 | 41..=44 | 0x1f01)
                }
                27 if matches!(tag, 17 | 0x4a) => base = text,
                49 | 71 => function.origin = value,
                58 => function.file = value as usize,
                59 => function.line = value,
                // DW_OP_addr, alone in the location of a variable.
                2 if *tag == 52 && text.len() == 1 + address && text[0] == 3 => {
                    function.lo = Reader(&text[1..], data.1).num(address)?;
                    function.hi = function.lo;
                    fixed = true;
                }
                // DW_OP_const4u or DW_OP_const8u, and the operation that finds the
                // storage of the thread.
                2 if *tag == 52
                    && text.len() == 2 + address
                    && matches!(text[0], 12 | 14)
                    && matches!(text[1 + address], 0x9b | 0xe0) =>
                {
                    function.lo = Reader(&text[1..], data.1).num(address)?;
                    function.hi = function.lo;
                    fixed = true;
                }
                88 => function.call_file = value as usize,
                89 => function.call_line = value,
                _ => {}
            }
        }
        if matches!(tag, 29 | 46 | 52) {
            let position = (size - cursor) as u64;
            if !function.name.is_empty() || function.origin != 0 {
                let place = (function.file, function.line);
                names.insert(
                    position,
                    (function.name, function.plain, place, function.origin),
                );
            }
            if fixed {
                variables.push(function);
                continue;
            }
            if relative && function.parts.is_empty() {
                function.hi = function.lo.checked_add(function.hi)?
            }
            if let Some(&(lo, hi)) = function.parts.first() {
                (function.lo, function.hi) = (lo, hi);
            }
            if function.hi > function.lo {
                functions.push(function)
            }
        }
    }
    if line_table? != home {
        return None;
    }
    for function in functions.iter_mut().chain(&mut variables) {
        // A call may lead to a function, and the function to its declaration.
        let mut origin = function.origin;
        for _ in 0..8 {
            let Some(&(name, plain, place, next)) = names.get(&origin) else {
                break;
            };
            if function.line == 0 {
                (function.file, function.line) = place
            }
            origin = next;
            if !name.is_empty() {
                (function.name, function.plain) = (name, plain);
                break;
            }
        }
    }
    Some(Entries {
        functions,
        variables,
        base,
    })
}

pub struct Debug<'a> {
    strings: Strings<'a>,
    lists: Ranges<'a>,
    abbrev: &'a [u8],
    info: &'a [u8],
    units: BTreeMap<usize, Unit<'a>>,
    /// For the place of each line table, the units of entries that name it.
    homes: OnceCell<HashMap<usize, Vec<(Reader<'a>, usize)>>>,
    declared: OnceCell<Places>,
}
/// Whether it is a variable, and its address; then its unit, and its number there.
type Places = HashMap<(bool, u64), Vec<(usize, usize)>>;
pub struct Frame<'a> {
    pub file: Vec<u8>,
    pub line: u64,
    pub function: &'a [u8],
    /// The function has a name of the source only, as one of C++ without a linkage name.
    /// The reference then takes the symbol around the place, if there is one.
    pub plain: bool,
    pub discriminator: u64,
}

impl<'a> Debug<'a> {
    /// Read the sections. `big` says that the numbers start with their high byte.
    pub fn parse(big: bool, section: impl Fn(&[u8]) -> &'a [u8]) -> Self {
        let strings = Strings {
            debug: section(b".debug_str"),
            lines: section(b".debug_line_str"),
            offsets: section(b".debug_str_offsets"),
            addresses: section(b".debug_addr"),
            big,
            first_offset: 0,
            first_address: 0,
        };
        let lists = Ranges {
            old: section(b".debug_ranges"),
            new: section(b".debug_rnglists"),
        };
        let lines = section(b".debug_line");
        let mut data = Reader(lines, big);
        let mut units = BTreeMap::new();
        while !data.0.is_empty() {
            let pos = lines.len() - data.0.len();
            let Some((unit, width)) = data.unit() else {
                break;
            };
            let Some(joined) = line_unit(unit, width, &strings, true) else {
                continue;
            };
            let mut end = 0;
            let spans = joined.rows.iter().map(|row| {
                end = row.hi.max(end);
                (row.lo, end)
            });
            let unit = Unit {
                data: unit,
                width,
                spans: spans.collect(),
                lines: OnceCell::new(),
                entries: OnceCell::new(),
            };
            units.insert(pos, unit);
        }
        Self {
            strings,
            lists,
            abbrev: section(b".debug_abbrev"),
            info: section(b".debug_info"),
            units,
            homes: OnceCell::new(),
            declared: OnceCell::new(),
        }
    }
    fn lines<'s>(&'s self, unit: &'s Unit<'a>) -> Option<&'s Lines<'a>> {
        let read = || line_unit(unit.data, unit.width, &self.strings, false);
        unit.lines.get_or_init(read).as_ref()
    }
    /// The entries for the lines at `home`: of more than one unit, the last.
    fn entries<'s>(&'s self, home: usize, unit: &'s Unit<'a>) -> &'s Entries<'a> {
        let homes = self.homes.get_or_init(|| {
            let mut homes: HashMap<_, Vec<_>> = HashMap::new();
            let mut info = Reader(self.info, self.strings.big);
            while let Some((data, width)) = info.unit() {
                let head = Head::read(data, width, self.abbrev);
                if let Some(at) = head.and_then(|head| head.line_table(width, &self.strings)) {
                    homes.entry(at).or_default().push((data, width))
                }
            }
            homes
        });
        unit.entries.get_or_init(|| {
            let mut all = homes.get(&home).into_iter().flatten().rev();
            let read = |&(data, width): &(Reader<'a>, usize)| {
                info_unit(data, width, self.abbrev, self.lists, &self.strings, home)
            };
            all.find_map(read).unwrap_or_default()
        })
    }

    /// The file and line that declare the function at an address, or the variable with a
    /// name there. An empty name stands for any.
    pub fn declaration(&self, address: u64, variable: Option<&[u8]>) -> Option<(Vec<u8>, u64)> {
        // A compiler puts a number after the name of a variable that a function keeps.
        let own = |name: &[u8], f: &Function| {
            let rest = name.strip_prefix(f.name);
            rest.is_some_and(|r| r.is_empty() || r[0] == b'.')
        };
        let named = |f: &Function| variable.is_none_or(|name| name.is_empty() || own(name, f));
        let list = self.declared().get(&(variable.is_some(), address))?;
        list.iter().find_map(|(home, i)| {
            let unit = self.units.get(home)?;
            let entries = self.entries(*home, unit);
            let list = match variable {
                None => &entries.functions,
                Some(_) => &entries.variables,
            };
            let found = list.get(*i).filter(|f| named(f))?;
            let lines = self.lines(unit)?;
            Some((lines.path(entries.base, found.file), found.line))
        })
    }
    /// The functions and the variables that have a line, by their addresses.
    fn declared(&self) -> &Places {
        self.declared.get_or_init(|| {
            let mut places = Places::new();
            for (home, unit) in &self.units {
                let entries = self.entries(*home, unit);
                for (is_variable, list) in [(false, &entries.functions), (true, &entries.variables)]
                {
                    for (i, f) in list.iter().enumerate() {
                        if !f.inline && f.line != 0 {
                            let place = places.entry((is_variable, f.lo)).or_default();
                            place.push((*home, i))
                        }
                    }
                }
            }
            places
        })
    }

    pub fn frames(&self, pc: u64) -> Vec<Frame<'a>> {
        for (home, unit) in &self.units {
            let end = unit.spans.partition_point(|span| span.0 <= pc);
            if unit.spans[..end].last().is_none_or(|span| span.1 <= pc) {
                continue;
            }
            let Some(lines) = self.lines(unit) else {
                continue;
            };
            let end = lines.rows.partition_point(|row| row.lo <= pc);
            let Some(row) = lines.rows[..end].last().filter(|row| pc < row.hi) else {
                continue;
            };
            let entries = self.entries(*home, unit);
            let mut functions = entries
                .functions
                .iter()
                .filter(|f| f.holds(pc))
                .collect::<Vec<_>>();
            // Of two calls with the same instructions, the later entry is within the other.
            functions.reverse();
            functions.sort_by_key(|f| f.size());
            let mut output = vec![];
            // The reference gives the callers the discriminator of the place itself.
            let (mut file, mut line, disc) = (row.file, row.line.max(0) as u64, row.discriminator);
            for func in functions {
                let name = if func.inline && func.origin == 0 {
                    b"".as_slice()
                } else {
                    func.name
                };
                output.push(Frame {
                    file: lines.path(entries.base, file),
                    line,
                    function: name,
                    plain: func.plain,
                    discriminator: disc,
                });
                if !func.inline {
                    return output;
                }
                file = func.call_file;
                line = func.call_line;
            }
            output.push(Frame {
                file: lines.path(entries.base, file),
                line,
                function: b"",
                plain: false,
                discriminator: disc,
            });
            return output;
        }
        vec![]
    }
}
impl Lines<'_> {
    /// The path of a file, from the folder that the unit was built in.
    fn path(&self, base: &[u8], index: usize) -> Vec<u8> {
        let Some(file) = self.files.get(index) else {
            return b"??".to_vec();
        };
        let mut result = vec![];
        let dir = self
            .directories
            .get(file.directory)
            .map_or(b"".as_slice(), |d| d.name);
        for part in [base, dir, file.name] {
            if part.is_empty() {
                continue;
            }
            if part.starts_with(b"/") {
                result.clear()
            }
            if !result.is_empty() && !result.ends_with(b"/") {
                result.push(b'/')
            }
            result.extend(part)
        }
        result
    }
}
