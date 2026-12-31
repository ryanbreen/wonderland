//! Lay out the edited object. An unlinked object is packed again from the start. An
//! executable keeps its loaded bytes and program headers where they were.
use super::{
    parts::{Part, ALLOC},
    symbols::{Entry, Place},
    *,
};
use crate::{
    layout::{file, section, symbol},
    targets::{self, Target},
    Layout,
};

pub(super) fn pair(spec: &[u8]) -> Result<(&[u8], &[u8])> {
    let i = spec
        .iter()
        .position(|x| *x == b'=')
        .ok_or_else(|| bad("expected NAME=VALUE"))?;
    if i == 0 || i + 1 == spec.len() {
        return Err(bad("empty section name or value"));
    }
    Ok((&spec[..i], &spec[i + 1..]))
}

/// What the options leave out.
pub(super) struct Mode {
    /// Every symbol that no option keeps, and the relocations that need one.
    pub all: bool,
    /// The debugging sections, and the symbols of sections and files.
    pub debug: bool,
}

impl Mode {
    fn new(args: &Args, strip: bool) -> Self {
        // `strip` with no word on what to drop drops everything.
        let implied = strip
            && ![
                "strip-debug",
                "strip-unneeded",
                "strip-symbol",
                "discard-all",
                "discard-locals",
                "only-keep-debug",
                "strip-dwo",
            ]
            .iter()
            .any(|k| args.has(k));
        let all = implied || args.has("strip-all") || args.has("strip-section-headers");
        Self {
            all,
            debug: all
                || args.has("strip-debug")
                || args.has("strip-unneeded")
                || args.has("discard-all"),
        }
    }
}

/// A string table that stores a string once, and stores none that ends another.
#[derive(Default)]
struct Strings<'a> {
    items: Vec<Cow<'a, [u8]>>,
}
impl<'a> Strings<'a> {
    fn add(&mut self, name: impl Into<Cow<'a, [u8]>>) -> usize {
        self.items.push(name.into());
        self.items.len() - 1
    }
    /// The table, and the offset of each string.
    fn finish(self) -> Result<(Vec<u8>, Vec<u32>)> {
        // Reversed, a string that ends another sorts directly before the strings it ends,
        // and the first of equal strings before the others. The last eight bytes tell most
        // of them apart.
        let end = |s: &[u8]| {
            let mut last = [0; 8];
            for (to, from) in last.iter_mut().zip(s.iter().rev()) {
                *to = *from
            }
            u64::from_be_bytes(last)
        };
        let mut order: Vec<(u64, usize)> = (self.items.iter().map(|s| end(s)).zip(0..)).collect();
        order.sort_unstable_by(|&(m, a), &(n, b)| {
            let text = || (self.items[b].iter().rev()).cmp(self.items[a].iter().rev());
            n.cmp(&m).then_with(text).then(a.cmp(&b))
        });
        let mut holder: Vec<usize> = (0..self.items.len()).collect();
        for two in order.windows(2) {
            let [(_, long), (_, short)] = [two[0], two[1]];
            if self.items[long].ends_with(&self.items[short]) {
                holder[short] = holder[long]
            }
        }
        let (mut table, mut offsets) = (vec![0], vec![0; self.items.len()]);
        for (i, item) in self.items.iter().enumerate() {
            if holder[i] == i && !item.is_empty() {
                offsets[i] =
                    u32::try_from(table.len()).map_err(|_| bad("string table too large"))?;
                table.extend_from_slice(item);
                table.push(0);
            }
        }
        for (i, item) in self.items.iter().enumerate() {
            if holder[i] != i && !item.is_empty() {
                let whole = holder[i];
                offsets[i] = offsets[whole] + (self.items[whole].len() - item.len()) as u32;
            }
        }
        Ok((table, offsets))
    }
}

/// What an edit makes. Most of a large program stays as it is, so the input's own bytes
/// become the output instead of a copy of them.
#[derive(Default)]
pub(super) struct Edited {
    /// The output without the bytes that are kept.
    bytes: Vec<u8>,
    /// The part of the input that the output has at the same place, or nothing.
    kept: Range<usize>,
    /// New contents within that part.
    changes: Vec<(usize, Vec<u8>)>,
    /// Whether the output is an ELF file, and not `-O binary`'s.
    elf: bool,
}
impl Edited {
    /// How far the output goes.
    fn len(&self) -> usize {
        self.bytes.len() + self.kept.len()
    }
    /// Pad to a section's alignment. Nothing maps these sections from the file, so no more than
    /// a page is needed for any of them.
    fn align(&mut self, align: u64) -> Result<u64> {
        let align = align.max(1);
        if !align.is_power_of_two() {
            return Err(bad("invalid section alignment"));
        }
        let end = (self.len())
            .checked_next_multiple_of(align.min(0x1000) as usize)
            .ok_or_else(|| bad("alignment overflow"))?;
        grow(&mut self.bytes, end - self.kept.len(), 0)?;
        Ok(end as u64)
    }
    /// Put the contents of a section into its place in the image.
    fn place(&mut self, at: usize, data: Cow<[u8]>) -> Result<()> {
        let outside = || bad("invalid mapped section extent");
        let end = at.checked_add(data.len()).ok_or_else(outside)?;
        // Program headers at the end of an image follow its sections.
        let cut = match self.kept.is_empty() {
            true => end,
            false => self.kept.start.clamp(at, end),
        };
        if at < cut {
            let place = self.bytes.get_mut(at..cut).ok_or_else(outside)?;
            place.copy_from_slice(&data[..cut - at]);
        }
        if cut < end {
            if end > self.kept.end {
                return Err(outside());
            }
            if let Cow::Owned(mut data) = data {
                self.changes.push((cut, data.split_off(cut - at)));
            }
        }
        Ok(())
    }
    /// The output, from the input that was edited.
    pub fn onto(self, mut input: Vec<u8>) -> Result<Vec<u8>> {
        let mut data = self.bytes;
        if !self.kept.is_empty() {
            let (head, tail) = data.split_at(self.kept.start);
            input[..head.len()].copy_from_slice(head);
            for (at, new) in &self.changes {
                input[*at..][..new.len()].copy_from_slice(new);
            }
            input.truncate(self.kept.end);
            input.extend_from_slice(tail);
            data = input;
        }
        if self.elf {
            let result = Elf::parse(&data).map_err(bad)?;
            for section in &result.sections {
                if matches!(section.kind, 2 | 11) {
                    result.symbols(section).map_err(bad)?;
                }
            }
        }
        Ok(data)
    }
}

impl From<Vec<u8>> for Edited {
    /// Output that needs no check.
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            ..Default::default()
        }
    }
}

/// `-O binary`: the contents of the loaded sections, placed by load address.
fn binary(parts: &[Part], args: &Args) -> Result<Vec<u8>> {
    let mut spans: Vec<_> = parts
        .iter()
        .filter(|p| p.live() && p.flags & ALLOC != 0 && p.kind != 8 && !p.data.is_empty())
        .map(|p| (p.lma, &p.data))
        .collect();
    spans.sort_by_key(|(a, _)| *a);
    let base = spans.first().map_or(0, |(addr, _)| *addr);
    let mut bytes = Vec::new();
    let fill = args.get("gap-fill").map(number).transpose()?.unwrap_or(0) as u8;
    for (addr, data) in spans {
        let at = (addr - base) as usize;
        let end = at
            .checked_add(data.len())
            .ok_or_else(|| bad("invalid binary extent"))?;
        grow(&mut bytes, end, fill)?;
        bytes[at..end].copy_from_slice(data);
    }
    if let Some(v) = args.get("pad-to") {
        grow(&mut bytes, number(v)?.saturating_sub(base) as usize, fill)?
    }
    Ok(bytes)
}

pub(super) fn grow(data: &mut Vec<u8>, n: usize, fill: u8) -> Result<()> {
    if n > data.len() {
        if n - data.len() > 256 * 1024 * 1024 {
            return Err(bad("too many bytes to fill"));
        }
        data.try_reserve(n - data.len())
            .map_err(|_| bad("output too large"))?;
        data.resize(n, fill)
    }
    Ok(())
}

/// Describe a flat input as a relocatable data object. It then takes the
/// same section, symbol, and serialization path as an existing ELF input.
pub(super) fn from_binary(
    input: &[u8],
    filename: &[u8],
    args: &Args,
    strip: bool,
    dest: &[u8],
) -> Result<Vec<u8>> {
    let Target {
        layout: l, machine, ..
    } = match args.get("output-target") {
        None | Some(b"binary") => targets::GENERIC,
        Some(name) => targets::named(name)
            .ok_or_else(|| args.report(&[dest, b": invalid bfd target"].concat()))?,
    };
    if let Some(arch) = args.get("binary-architecture").filter(|_| !args.flat()) {
        if !targets::takes(machine, arch) {
            return Err(args.report(&[b"architecture ", arch, b" unknown"].concat()));
        }
    }
    let mut header = vec![0; l.file_header()];
    header[..4].copy_from_slice(b"\x7fELF");
    header[4] = if l.wide { 2 } else { 1 };
    header[5] = if l.little { 1 } else { 2 };
    header[6] = 1;
    if machine == 40 {
        // ELF for the Arm Architecture: ELFOSABI_ARM marks a file of no EABI version.
        header[7] = 97
    }
    l.put_half(&mut header, 16, 1);
    l.put_half(&mut header, 18, machine);
    l.put_word(&mut header, 20, 1);
    l.put_half(&mut header, l.at(file::EHSIZE), l.file_header() as u16);
    l.put_half(
        &mut header,
        l.at(file::SHENTSIZE),
        l.section_header() as u16,
    );
    let mut default = b"_binary_".to_vec();
    default.extend(
        filename
            .iter()
            .map(|&b| if b.is_ascii_alphanumeric() { b } else { b'_' }),
    );
    let prefix = args.get("binary-symbol-prefix").unwrap_or(&default);
    let mut names = vec![0];
    let mut records = vec![0; l.symbol()];
    for (suffix, index, value) in [
        (b"_start".as_slice(), 1, 0),
        (b"_end", 1, input.len()),
        (b"_size", 0xfff1, input.len()),
    ] {
        let offset = names.len() as u32;
        names.extend([prefix, suffix, b"\0"].concat());
        records.extend(record(l, offset, (0x10, 0), index, value as u64, 0));
    }
    let sections = vec![
        Section::default(),
        Section {
            name: b".data",
            kind: 1,
            flags: 3,
            align: 1,
            data: input,
            size: input.len() as u64,
            ..Default::default()
        },
        Section {
            name: b".symtab",
            kind: 2,
            link: 3,
            info: 1,
            align: l.address_size() as u64,
            entsize: l.symbol() as u64,
            data: &records,
            size: records.len() as u64,
            ..Default::default()
        },
        Section {
            name: b".strtab",
            kind: 3,
            align: 1,
            data: &names,
            size: names.len() as u64,
            ..Default::default()
        },
        Section {
            name: b".shstrtab",
            kind: 3,
            align: 1,
            ..Default::default()
        },
    ];
    let elf = Elf {
        bytes: &header,
        layout: l,
        machine,
        flags: 0,
        kind: 1,
        entry: 0,
        shoff: 0,
        phoff: 0,
        shstrndx: 4,
        sections,
        programs: Vec::new(),
        bases: Vec::new(),
    };
    transform(&elf, args, strip, dest)?.onto(Vec::new())
}

/// One entry of a symbol table.
fn record(
    l: Layout,
    name: u32,
    (info, other): (u8, u8),
    section: u16,
    value: u64,
    size: u64,
) -> Vec<u8> {
    let mut row = vec![0; l.symbol()];
    l.put_word(&mut row, 0, name);
    row[l.at(symbol::INFO)] = info;
    row[l.at(symbol::OTHER)] = other;
    l.put_half(&mut row, l.at(symbol::SHNDX), section);
    l.put_address(&mut row, l.at(symbol::VALUE), value);
    l.put_address(&mut row, l.at(symbol::SIZE), size);
    row
}

pub(super) fn transform(elf: &Elf, args: &Args, strip: bool, dest: &[u8]) -> Result<Edited> {
    let target = args.get("output-target").and_then(targets::named);
    let to = target.map_or(elf.layout, |t| t.layout);
    if elf.shstrndx == 0 {
        return Err(bad("missing section table"));
    }
    let mode = Mode::new(args, strip);
    let (mut parts, table) = parts::load(elf)?;
    parts::select(&mut parts, args, &mode)?;
    parts::ungroup(elf, &mut parts, args, &mode)?;
    let gone: Vec<bool> = parts.iter().map(|p| p.mapped && p.gone).collect();
    parts::modify(&mut parts, args, (elf.layout, to), elf.machine, dest)?;
    if args.flat() {
        return Ok(binary(&parts, args)?.into());
    }
    let related = |p: &Part| p.live() && p.rows.as_ref().is_some_and(|r| !r.rows.is_empty());
    if args.has("interleave") && parts.iter().any(related) {
        return Err(bad("relocations cannot follow interleaved bytes"));
    }
    if args.has("gap-fill") || args.has("pad-to") {
        return Err(bad("padding requires binary output"));
    }
    let entries = symbols::select(elf, table, &mut parts, args, &mode, dest)?;
    let machine = target.and_then(|t| targets::converted(elf, t));
    let machine = machine.unwrap_or(elf.machine);
    // Both forms of x86-64 files share their relocation types.
    let same = machine == elf.machine && (to == elf.layout || machine == 62);
    if !same {
        class::relocations(&mut parts, elf.machine, machine)?;
    }
    Output::number(elf, parts, entries, to)?.write(elf, (args, dest), &gone, machine)
}

struct Output<'a> {
    to: Layout,
    parts: Vec<Part<'a>>,
    entries: Vec<Entry<'a>>,
    /// The output index of each part, and of its relocations.
    index: Vec<u32>,
    relocations: Vec<u32>,
    /// The output index of the static symbol table, if there is one. Its strings follow it, but
    /// for the section numbers that have no room in it.
    table: u32,
    /// Whether there are such numbers.
    extended: bool,
    /// The output index of the section names, which come last.
    names: u32,
    /// The output index of each input symbol.
    symbols: Vec<u32>,
}

impl<'a> Output<'a> {
    fn number(
        elf: &Elf,
        parts: Vec<Part<'a>>,
        entries: Vec<Entry<'a>>,
        to: Layout,
    ) -> Result<Self> {
        let (mut index, mut relocations) = (vec![0; parts.len()], vec![0; parts.len()]);
        let mut next = 1;
        for (i, p) in parts.iter().enumerate().filter(|(_, p)| p.live()) {
            index[i] = next;
            next += 1;
            if p.rows.is_some() {
                relocations[i] = next;
                next += 1;
            }
        }
        let mut table = 0;
        if !entries.is_empty() || relocations.iter().any(|&n| n != 0) {
            table = next;
            next += 2;
        }
        let extended = table != 0 && next >= 0xff00;
        next += u32::from(extended);
        let count = entries.iter().map(|e| e.source + 1).max().unwrap_or(1);
        let mut symbols = vec![0; count];
        for (i, e) in entries.iter().enumerate().filter(|(_, e)| e.source != 0) {
            symbols[e.source] = i as u32 + 1
        }
        // A relocation section that a group lists follows its target around.
        for (i, s) in elf.sections.iter().enumerate() {
            if matches!(s.kind, 4 | 9) && s.flags & ALLOC == 0 {
                index[i] = relocations[s.info as usize]
            }
        }
        Ok(Self {
            to,
            parts,
            entries,
            index,
            relocations,
            table,
            extended,
            names: next,
            symbols,
        })
    }

    /// The symbols, their strings, and the section numbers that have no room in them.
    fn symbol_table(&self, args: &Args, dest: &[u8]) -> Result<[Vec<u8>; 3]> {
        for e in &self.entries {
            let (what, n) = match (self.to.holds_address(e.value), self.to.holds(e.size)) {
                (true, true) => continue,
                (true, _) => (&b"': size"[..], e.size),
                _ => (&b"': value"[..], e.value),
            };
            let name = match e.section {
                Place::Part(n) if e.name.is_empty() => &self.parts[n].name[..],
                _ => &e.name,
            };
            return Err(too_large(
                args,
                dest,
                &[b"symbol `", name, what].concat(),
                n,
            ));
        }
        let mut strings = Strings::default();
        let names: Vec<usize> = self
            .entries
            .iter()
            .map(|e| strings.add(&e.name[..]))
            .collect();
        let (strings, offsets) = strings.finish()?;
        let mut records = vec![0; self.to.symbol()];
        let mut far = vec![0; 4];
        for (e, name) in self.entries.iter().zip(names) {
            let section = match e.section {
                Place::Undefined => 0,
                Place::Reserved(n) => n as u16,
                Place::Part(n) => match self.index[n] {
                    // SHN_XINDEX
                    index @ 0xff00.. => {
                        let at = far.len();
                        far.resize(at + 4, 0);
                        self.to.put_word(&mut far, at, index);
                        0xffff
                    }
                    index => index as u16,
                },
            };
            far.resize(records.len() / self.to.symbol() * 4 + 4, 0);
            let marks = (e.binding << 4 | e.kind, e.other);
            records.extend(record(
                self.to,
                offsets[name],
                marks,
                section,
                e.value,
                e.size,
            ));
        }
        Ok([records, strings, far])
    }

    /// Repair the section and symbol indices that contents hold. Others stay as they are.
    fn contents(&self, p: &Part, from: Layout) -> Result<Option<Vec<u8>>> {
        let mut data;
        match p.kind {
            // The dynamic symbols name sections too.
            11 => {
                data = p.data.to_vec();
                let at = from.at(symbol::SHNDX);
                for sym in data.chunks_exact_mut(from.symbol()) {
                    let old = from.half(sym, at);
                    if old < 0xff00 {
                        let new = *self
                            .index
                            .get(old as usize)
                            .ok_or_else(|| bad("invalid table reference"))?;
                        // Dynamic symbols have no other place for a number.
                        if new >= 0xff00 {
                            return Err(bad("too many sections for the dynamic symbols"));
                        }
                        from.put_half(sym, at, new as u16);
                    }
                }
            }
            17 if !p.data.is_empty() => {
                let flags = p.data.get(..4).ok_or_else(|| bad("invalid group"))?;
                let flags = from.word(flags, 0);
                data = vec![0; 4];
                self.to.put_word(&mut data, 0, flags);
                for member in p.data.chunks_exact(4).skip(1) {
                    let new = self.index.get(from.word(member, 0) as usize);
                    let new = *new.ok_or_else(|| bad("invalid group member"))?;
                    if new != 0 {
                        let at = data.len();
                        data.resize(at + 4, 0);
                        self.to.put_word(&mut data, at, new)
                    }
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(data))
    }

    /// The relocations against a section.
    fn rows(&self, p: &Part, rows: &parts::Rows, args: &Args, dest: &[u8]) -> Result<Vec<u8>> {
        let mut data;
        let (to, addend) = (self.to, rows.kind == 4);
        let size = to.address_size();
        data = vec![0; rows.rows.len() * to.relocation(addend)];
        let holds = |what, n| match what {
            "offset" => to.holds_address(n),
            what => what == "addend" || to.holds(n),
        };
        for (r, row) in rows
            .rows
            .iter()
            .zip(data.chunks_exact_mut(to.relocation(addend)))
        {
            let symbol = self.symbols[r.symbol as usize];
            for (what, n, fits) in [
                ("offset", r.offset, true),
                ("symbol", symbol.into(), symbol < 1 << 24),
                ("type", r.kind.into(), r.kind < 1 << 8),
                (
                    "addend",
                    r.addend,
                    !addend || i32::try_from(r.addend as i64).is_ok(),
                ),
            ] {
                if to.wide || fits && holds(what, n) {
                    continue;
                }
                let place = format!("+{:x}: relocation {what}", r.offset);
                let what = [&p.name[..], place.as_bytes()].concat();
                too_large(args, dest, &what, n);
                return Err(args.report(&[dest, b": bad value"].concat()));
            }
            to.put_address(row, 0, r.offset);
            let info = to.join(symbol, r.kind);
            to.put_address(row, size, info);
            if addend {
                to.put_address(row, 2 * size, r.addend)
            }
        }
        Ok(data)
    }

    fn write(
        mut self,
        elf: &Elf,
        (args, dest): (&Args, &[u8]),
        gone: &[bool],
        machine: u16,
    ) -> Result<Edited> {
        let to = self.to;
        let head = to.file_header();
        let empty = args.has("extract-symbol");
        let mut kept = 0..0;
        let mut data = if elf.programs.is_empty() {
            elf.bytes[..elf.layout.file_header()].to_vec()
        } else {
            let hollow = args.has("only-keep-debug");
            if !hollow && !empty && !gone.contains(&true) && to == elf.layout {
                kept = segments::extent(elf);
            }
            segments::image(elf, &mut self.parts, gone, hollow, &kept)?
        };
        if to != elf.layout {
            let wrong = |what: &[u8], n| too_large(args, dest, what, n);
            class::headers(&mut data, elf, &self.parts, to, wrong)?;
        }
        to.put_half(&mut data, 18, machine);
        if empty {
            let table = to.address(&data, to.at(file::PHOFF)) as usize;
            let end = (table + elf.programs.len() * to.program_header()).max(head);
            data.get_mut(end..)
                .ok_or_else(|| bad("program headers extend beyond the output"))?
                .fill(0);
        }
        let entry = match args.get("set-start") {
            Some(v) => number(v)?,
            None if empty => 0,
            None => elf.entry,
        };
        let entry = match args.start.map_or(entry, |change| change.apply(entry)) {
            sum if args.start.is_some() && !elf.layout.wide && !to.wide => sum as u32 as u64,
            sum => sum,
        };
        if !to.holds_address(entry) {
            return Err(too_large(args, dest, b"start address", entry));
        }
        to.put_address(&mut data, to.at(file::ENTRY), entry);
        if let Some(machine) = args.get("alt-machine-code") {
            let machine = number(machine)? as u16;
            to.put_half(&mut data, 18, machine);
        }

        let headers = !args.has("strip-section-headers");
        let mut out = Edited {
            bytes: data,
            kept,
            elf: true,
            ..Default::default()
        };
        let mut parts = std::mem::take(&mut self.parts);
        for (i, p) in parts
            .iter_mut()
            .enumerate()
            // Without headers, only what a loader reads is left to find.
            .filter(|(_, p)| p.live() && (headers || p.flags & ALLOC != 0))
        {
            if p.kind != 8 {
                if let Some(data) = self.contents(p, elf.layout)? {
                    p.data = data.into();
                }
                p.size = p.data.len() as u64;
            }
            if p.mapped {
                if p.kind != 8 && !empty {
                    if p.offset < head as u64 {
                        return Err(bad("invalid mapped section extent"));
                    }
                    let mut data = std::mem::take(&mut p.data);
                    let old = elf.sections[i].size;
                    // Notes of the smaller class leave a gap.
                    if to != elf.layout && p.size < old {
                        data.to_mut().resize(old as usize, 0)
                    } else if old != p.size || elf.sections[i].kind == 8 {
                        return Err(bad("cannot resize a mapped section"));
                    }
                    out.place(p.offset as usize, data)?;
                }
                continue;
            }
            p.offset = out.align(match elf.programs.is_empty() {
                true => p.align.min(to.address_size() as u64),
                false => p.align,
            })?;
            if p.kind != 8 {
                out.bytes.extend_from_slice(&p.data);
            }
        }
        self.parts = parts;
        let mut directory = vec![[0u64; 10]; self.names as usize + 1];
        let mut strings = Strings::default();
        let mut names = vec![strings.add(&b""[..]); directory.len()];
        if self.table != 0 {
            let [records, text, far] = self.symbol_table(args, dest)?;
            let locals = self.entries.iter().filter(|e| e.binding == 0).count() as u64 + 1;
            let t = self.table as usize;
            names[t] = strings.add(&b".symtab"[..]);
            let size = to.address_size() as u64;
            let at = out.align(size)?;
            out.bytes.extend(&records);
            directory[t] = [
                2,
                0,
                0,
                at,
                records.len() as u64,
                t as u64 + 1 + u64::from(self.extended),
                locals,
                size,
                to.symbol() as u64,
                0,
            ];
            let mut next = t + 1;
            if self.extended {
                let (at, size) = (out.align(4)?, far.len() as u64);
                directory[next] = [18, 0, 0, at, size, t as u64, 0, 4, 4, 0];
                out.bytes.extend(far);
                next += 1;
            }
            names[next] = strings.add(&b".strtab"[..]);
            directory[next] = [3, 0, 0, out.len() as u64, text.len() as u64, 0, 0, 1, 0, 0];
            out.bytes.extend(text);
        }
        let last = self.names as usize;
        names[last] = strings.add(&b".shstrtab"[..]);
        for (i, p) in self.parts.iter().enumerate().filter(|(_, p)| p.live()) {
            let n = self.index[i] as usize;
            names[n] = strings.add(&p.name[..]);
            let link = match p.link {
                0 => 0,
                _ if p.kind == 17 => self.table,
                old => self.index.get(old as usize).copied().unwrap_or(0),
            };
            let info = match p.kind {
                17 if p.size == 0 => 0,
                17 => self.symbols.get(p.info as usize).copied().unwrap_or(0),
                _ if p.kind != 8 && (matches!(p.kind, 4 | 9) || p.flags & 0x40 != 0) => {
                    self.index.get(p.info as usize).copied().unwrap_or(0)
                }
                _ => p.info,
            };
            for (what, value, fits) in [
                (&b"': flags"[..], p.flags, to.holds(p.flags)),
                (b"': address", p.addr, to.holds_address(p.addr)),
                (b"': size", p.size, to.holds(p.size)),
                (b"': alignment", p.align, to.holds(p.align)),
                (b"': size of its entries", p.entsize, to.holds(p.entsize)),
            ] {
                if !fits {
                    let what = [b"section `", &p.name[..], what].concat();
                    return Err(too_large(args, dest, &what, value));
                }
            }
            directory[n] = [
                p.kind.into(),
                p.flags,
                p.addr,
                p.offset,
                p.size,
                link.into(),
                info.into(),
                p.align,
                p.entsize,
                0,
            ];
            if let (Some(name), Some(rows)) = (p.relocation_name(), &p.rows) {
                let bytes = self.rows(p, rows, args, dest)?;
                let n = self.relocations[i] as usize;
                names[n] = strings.add(name);
                let size = to.address_size() as u64;
                let at = out.align(size)?;
                out.bytes.extend(&bytes);
                let step = to.relocation(rows.kind == 4) as u64;
                directory[n] = [
                    rows.kind.into(),
                    0x40 | (p.flags & 0x200),
                    0,
                    at,
                    bytes.len() as u64,
                    self.table.into(),
                    self.index[i].into(),
                    size,
                    step,
                    0,
                ];
            }
        }
        if self.extended {
            names[self.table as usize + 1] = strings.add(&b".symtab_shndx"[..]);
        }
        if !headers {
            to.put_address(&mut out.bytes, to.at(file::SHOFF), 0);
            out.bytes[to.at(file::SHENTSIZE)..head].fill(0);
            // Nothing is left to check.
            out.elf = false;
            return Ok(out);
        }
        let (text, offsets) = strings.finish()?;
        directory[last] = [3, 0, 0, out.len() as u64, text.len() as u64, 0, 0, 1, 0, 0];
        out.bytes.extend(text);
        let start = out.align(to.address_size() as u64)?;
        to.put_address(&mut out.bytes, to.at(file::SHOFF), start);
        // The header has no room for numbers from SHN_LORESERVE on. The first section header has
        // them instead (gABI, "ELF Header").
        let (mut count, mut strings) = (directory.len(), last);
        if count >= 0xff00 {
            directory[0][4] = count as u64;
            count = 0;
        }
        if strings >= 0xff00 {
            directory[0][5] = last as u64;
            strings = 0xffff;
        }
        if elf.programs.len() >= 0xffff {
            directory[0][6] = elf.programs.len() as u64;
        }
        for (place, value) in [
            (file::SHENTSIZE, to.section_header()),
            (file::SHNUM, count),
            (file::SHSTRNDX, strings),
        ] {
            to.put_half(&mut out.bytes, to.at(place), value as u16);
        }
        for (row, name) in directory.iter().zip(names) {
            let [kind, flags, addr, offset, size, link, info, align, entsize, _] = *row;
            let mut header = vec![0; to.section_header()];
            to.put_word(&mut header, 0, offsets[name]);
            to.put_word(&mut header, 4, kind as u32);
            to.put_word(&mut header, to.at(section::LINK), link as u32);
            to.put_word(&mut header, to.at(section::INFO), info as u32);
            for (place, value) in [
                (section::FLAGS, flags),
                (section::ADDR, addr),
                (section::OFFSET, offset),
                (section::SIZE, size),
                (section::ALIGN, align),
                (section::ENTSIZE, entsize),
            ] {
                to.put_address(&mut header, to.at(place), value);
            }
            out.bytes.extend(header);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited(elf: &Elf, args: &Args, strip: bool, dest: &[u8]) -> Result<Vec<u8>> {
        transform(elf, args, strip, dest)?.onto(elf.bytes.to_vec())
    }

    #[test]
    fn shared_string_table_survives_symbol_edit() {
        let import = Args::parse(
            "objcopy",
            ["-Ibinary", "-Oelf64-x86-64"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap();
        let bytes = from_binary(b"data", b"asset", &import, false, b"").unwrap();
        let mut elf = Elf::parse(&bytes).unwrap();
        // Model a compiler which puts symbol and section names together.
        elf.sections[elf.shstrndx].data = elf.sections[3].data;
        elf.sections[2].link = elf.shstrndx as u32;
        let rename = Args::parse(
            "objcopy",
            ["--redefine-sym", "_binary_asset_start=first"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap();
        let output = edited(&elf, &rename, false, b"").unwrap();
        let parsed = Elf::parse(&output).unwrap();
        let table = parsed.section(b".symtab").unwrap();
        assert_eq!(parsed.symbols(table).unwrap()[1].name, b"first");
        assert_eq!(parsed.section(b".data").unwrap().data, b"data");
    }

    #[test]
    fn large_is_a_section_flag_of_x86_64_alone() {
        // The pinned reference has no x86-64 target, so no captured case holds this.
        let flags = |target: &str| {
            let words = ["-Ibinary", target, "--set-section-flags=.data=alloc,large"];
            let args = Args::parse("objcopy", words.into_iter().map(OsString::from)).unwrap();
            let bytes = from_binary(b"data", b"asset", &args, false, b"").ok()?;
            Some(Elf::parse(&bytes).unwrap().section(b".data").unwrap().flags)
        };
        assert_eq!(flags("-Oelf64-x86-64"), Some(0x1000_0003));
        assert_eq!(flags("-Oelf64-littleaarch64"), None);
    }

    #[test]
    fn preserve_references_when_localizing_a_global() {
        let import = Args::parse(
            "objcopy",
            ["-Ibinary", "-Oelf64-x86-64"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap();
        let bytes = from_binary(&[0; 8], b"asset", &import, false, b"").unwrap();
        let mut elf = Elf::parse(&bytes).unwrap();
        let mut rel = [0; 24];
        rel[8] = 1;
        rel[12] = 1;
        elf.sections.push(Section {
            name: b".rela.data",
            kind: 4,
            link: 2,
            info: 1,
            data: &rel,
            entsize: 24,
            ..Default::default()
        });
        elf.sections.push(Section {
            name: b".group",
            kind: 17,
            link: 2,
            info: 2,
            data: &[1, 0, 0, 0, 1, 0, 0, 0],
            entsize: 4,
            ..Default::default()
        });
        let localize = Args::parse(
            "objcopy",
            ["--localize-symbol", "_binary_asset_end"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap();
        let output = edited(&elf, &localize, false, b"").unwrap();
        let image = Elf::parse(&output).unwrap();
        let syms = image.symbols(image.section(b".symtab").unwrap()).unwrap();
        let signature = syms[image.section(b".group").unwrap().info as usize];
        assert_eq!(signature.name, b"_binary_asset_end");
        assert_eq!(signature.bind(), 0);
        let rel = image
            .relocations(image.section(b".rela.data").unwrap())
            .unwrap();
        assert_eq!(rel[0].symbol.unwrap().name, b"_binary_asset_start");
        let remove = Args::parse(
            "strip",
            ["-N", "_binary_asset_start"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap();
        assert!(transform(&elf, &remove, true, b"").is_err());
    }

    fn parse(words: &[&str]) -> Args {
        Args::parse("objcopy", words.iter().map(OsString::from)).unwrap()
    }

    // The reference's compressor makes other bytes, so no captured case holds these.
    #[test]
    fn compressed_debugging_sections_expand_to_the_same_bytes() {
        let words = ["-Ibinary", "-Oelf64-littleaarch64"];
        let bytes = from_binary(b"data", b"asset", &parse(&words), false, b"").unwrap();
        let text = b"the same words, the same words, the same words; ".repeat(20);
        let mut elf = Elf::parse(&bytes).unwrap();
        elf.sections.push(Section {
            name: b".debug_str",
            kind: 1,
            data: &text,
            align: 1,
            ..Default::default()
        });
        for (form, name, kind) in [
            ("zlib", b".debug_str".as_slice(), Some(1)),
            ("zlib-gabi", b".debug_str", Some(1)),
            ("zlib-gnu", b".zdebug_str", None),
            ("zstd", b".debug_str", Some(2)),
        ] {
            let args = parse(&[&format!("--compress-debug-sections={form}")]);
            let small = edited(&elf, &args, false, b"").unwrap();
            let small = Elf::parse(&small).unwrap();
            let section = small.section(name).unwrap();
            assert!(section.data.len() < text.len() / 2, "{form}");
            match kind {
                Some(kind) => assert_eq!(section.data[..4], [kind, 0, 0, 0], "{form}"),
                None => assert_eq!(section.data[..4], *b"ZLIB", "{form}"),
            }
            let args = parse(&["--decompress-debug-sections"]);
            let whole = edited(&small, &args, false, b"").unwrap();
            let whole = Elf::parse(&whole).unwrap();
            assert_eq!(whole.section(b".debug_str").unwrap().data, text, "{form}");
        }
    }

    // The pinned reference gave these names for the fixture short.o of objcopy's suite.
    #[test]
    fn a_short_compression_header_changes_only_the_name() {
        let words = ["-Ibinary", "-Oelf64-littleaarch64"];
        let bytes = from_binary(b"data", b"asset", &parse(&words), false, b"").unwrap();
        let mut elf = Elf::parse(&bytes).unwrap();
        elf.sections.push(Section {
            name: b".zdebug_str",
            kind: 1,
            data: b"ZLIB\0\0\0\0",
            align: 1,
            ..Default::default()
        });
        for (form, name) in [
            ("none", b".debug_str".as_slice()),
            ("zlib", b".debug_str"),
            ("zlib-gnu", b".zdebug_str"),
        ] {
            let args = parse(&[&format!("--compress-debug-sections={form}")]);
            let out = edited(&elf, &args, false, b"").unwrap();
            let out = Elf::parse(&out).unwrap();
            let data = out.section(name).map(|s| s.data);
            assert_eq!(data, Some(b"ZLIB\0\0\0\0".as_slice()), "{form}");
        }
    }

    // The pinned reference adds the flags that the name stands for.
    #[test]
    fn the_flags_of_a_new_section_are_those_that_the_user_gives() {
        let payload = std::env::temp_dir().join(format!("elf-flags-{}", std::process::id()));
        fs::write(&payload, b"payload").unwrap();
        let words = ["-Ibinary", "-Oelf64-littleaarch64"];
        let bytes = from_binary(b"data", b"asset", &parse(&words), false, b"").unwrap();
        let elf = Elf::parse(&bytes).unwrap();
        let add = format!("--add-section=.text.new={}", payload.display());
        for (flags, expected) in [(None, 6), (Some("alloc,readonly"), 2)] {
            let set = flags.map(|flags| format!("--set-section-flags=.text.new={flags}"));
            let words: Vec<&str> = [Some(&add), set.as_ref()]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect();
            let out = edited(&elf, &parse(&words), false, b"").unwrap();
            let out = Elf::parse(&out).unwrap();
            assert_eq!(out.section(b".text.new").unwrap().flags, expected);
        }
        fs::remove_file(payload).unwrap();
    }

    // The pinned reference refuses this option.
    #[test]
    fn binary_symbols_take_a_prefix() {
        let words = ["-Ibinary", "-Oelf64-littleaarch64"];
        let args = parse(&[&words[..], &["--binary-symbol-prefix=logo"]].concat());
        let bytes = from_binary(b"data", b"asset.png", &args, false, b"").unwrap();
        let elf = Elf::parse(&bytes).unwrap();
        let symbols = elf.symbols(elf.section(b".symtab").unwrap()).unwrap();
        let names: Vec<_> = symbols.iter().map(|s| s.name).collect();
        for name in ["logo_start", "logo_end", "logo_size"] {
            assert!(names.contains(&name.as_bytes()), "{name}")
        }
    }

    #[test]
    fn a_symbol_can_be_in_a_section_past_the_reserved_numbers() {
        let words = ["-Ibinary", "-Oelf32-i386"];
        let bytes = from_binary(b"data", b"asset", &parse(&words), false, b"").unwrap();
        let mut elf = Elf::parse(&bytes).unwrap();
        let data = elf.sections[1].clone();
        // The symbols stay in the section that was the first.
        let name = |n: u8| Section {
            name: if n == 0 { b".last" } else { b".more" },
            ..data.clone()
        };
        elf.sections[1] = name(1);
        elf.sections.extend((0..0xff00).map(|_| name(1)));
        elf.sections.push(name(0));
        let last = elf.sections.len() - 1;
        let add = format!("--add-symbol=far=.last:2");
        let far = edited(&elf, &parse(&[&add]), false, b"").unwrap();
        let far = Elf::parse(&far).unwrap();
        // The table of symbols, their strings, and the names of the sections came after the first
        // one, and the numbers of the sections are new.
        let home = |elf: &Elf, name: &[u8]| {
            let symbols = elf.symbols(elf.section(b".symtab").unwrap()).unwrap();
            symbols.iter().find(|s| s.name == name).unwrap().shndx
        };
        assert_eq!(home(&far, b"far"), last - 3);
        assert_eq!(home(&far, b"_binary_asset_size"), crate::ABSOLUTE);
        assert_eq!(far.section_name(last - 3), b".last");
        // Another edit reads the numbers that this one wrote.
        let near = edited(&far, &parse(&["-R", ".more"]), false, b"");
        let near = near.unwrap_or_else(|e| panic!("{e}"));
        let near = Elf::parse(&near).unwrap();
        assert_eq!(near.section_name(home(&near, b"far")), b".last");
        assert!(near.section(b".symtab_shndx").is_none());
    }

    #[test]
    fn strip_keeps_loaded_bytes_at_the_same_offset() {
        let import = Args::parse(
            "objcopy",
            ["-Ibinary", "-Oelf64-x86-64"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap();
        // Reserve space before the payload for a single PT_LOAD header.
        let mut payload = vec![0; 56];
        payload.extend(b"loaded");
        let mut bytes = from_binary(&payload, b"asset", &import, false, b"").unwrap();
        let data = Elf::parse(&bytes).unwrap().shoff as usize + 64;
        bytes[16] = 2;
        bytes[32] = 64;
        bytes[54] = 56;
        bytes[56] = 1;
        bytes[64] = 1;
        bytes[68] = 6;
        bytes[72] = 120;
        bytes[96] = 6;
        bytes[104] = 6;
        bytes[data + 24] = 120;
        bytes[data + 32] = 6;
        let elf = Elf::parse(&bytes).unwrap();
        let output = edited(&elf, &Args::default(), true, b"").unwrap();
        let image = Elf::parse(&output).unwrap();
        assert!(image.section(b".symtab").is_none());
        assert_eq!(image.programs[0].data, b"loaded");
        assert_eq!(image.section(b".data").unwrap().offset, 120);
    }
}
