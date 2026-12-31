//! The disassembly of -d, -D, and -S.
use crate::{
    jumps::{Art, Colors},
    names::{self, Class, Label, Labels, Place},
    refused,
    source::Source,
    View,
};
use bu_a64::{Style, Token};
use bu_elf::{cli::*, kinds::older_name, versions::Versions};
use std::{borrow::Cow, io::Write};

/// The most memory that a section without contents may take.
const LIMIT: u64 = 1 << 30;
/// How many bytes of a data object go on one line.
const ROW: usize = 16;

/// A relocation, and the symbol that it refers to.
struct Fix {
    address: u64,
    kind: &'static str,
    name: Vec<u8>,
    addend: i64,
    /// Where an unlinked object's symbol is, or none if another file defines it.
    value: Option<u64>,
    /// The symbol has a name to show for its address.
    named: bool,
}

/// What a mapping symbol says about the bytes after it (AAELF64, "Mapping symbols").
#[derive(Clone, Copy, PartialEq)]
enum Contents {
    Code,
    /// Code in the T32 instructions of 32-bit Arm.
    Thumb,
    Data,
}

pub struct Code<'a, 'v> {
    v: &'v View<'a, 'v>,
    labels: Labels,
    source: Option<Source<'v>>,
    all: bool,
    zeros: bool,
    raw: bool,
    prefix: bool,
    addresses: bool,
    offsets: bool,
    every: bool,
    wide: bool,
    /// Whether data is stored high byte first.
    big: bool,
    /// Whether instructions are, which is only so in files of older Arm processors.
    big_code: bool,
    /// Whether to write the relocations after each instruction.
    fixes: bool,
    width: usize,
    only: Option<&'a [u8]>,
    jumps: Option<Colors>,
    colors: Colors,
    machine: Machine,
    /// The size of the last unit, which is also how data objects are grouped.
    unit: usize,
}

/// The symbol of a relocation, and its address if this file has it.
type Named<'a> = Option<(&'a [u8], Option<u64>)>;
/// A color for all of a text, or none if each part has its own.
type Ink = Option<Style>;

/// Whose instructions to read, and how to write them.
#[derive(Clone, Copy)]
enum Machine {
    A64(bu_a64::Options),
    A32 {
        names: bu_a32::Names,
        /// Which instructions there are, whatever the mapping symbols say.
        thumb: Option<bool>,
    },
    X86(bu_x86::Options),
}

/// What one line shows: an instruction, or data between instructions.
struct Unit {
    kind: Contents,
    size: usize,
    /// How many bytes make a number of the encoding.
    group: usize,
    tokens: Vec<Token>,
    /// Where a jump goes.
    jump: Option<u64>,
}

/// One section's bytes and what is known about them.
struct Part<'d> {
    index: usize,
    data: &'d [u8],
    base: u64,
    /// The address digits that every line of the section leaves room for.
    digits: usize,
    fixes: Vec<Fix>,
    map: Vec<(u64, Contents)>,
}
impl Part<'_> {
    fn bytes(&self, address: u64, size: usize) -> Option<&[u8]> {
        let at = usize::try_from(address.wrapping_sub(self.base)).ok()?;
        self.data.get(at..at.checked_add(size)?)
    }
    /// The contents at an address, and the size of the unit there.
    fn contents(&self, address: u64) -> (Contents, usize) {
        let next = self.map.partition_point(|(a, _)| *a <= address);
        let kind = match next {
            0 => self.map.first().map_or(Contents::Code, |m| m.1),
            n => self.map[n - 1].1,
        };
        match kind {
            Contents::Code => return (kind, 4),
            Contents::Thumb => return (kind, 2),
            Contents::Data => {}
        }
        (kind, self.piece(address, next))
    }
    /// Where the contents at an address start.
    fn start(&self, address: u64) -> u64 {
        let next = self.map.partition_point(|(a, _)| *a <= address);
        next.checked_sub(1)
            .map_or(self.base, |n| self.map[n].0.max(self.base))
    }
    /// The size of the data at an address, up to the next mapping symbol.
    fn piece(&self, address: u64, next: usize) -> usize {
        let room = self
            .map
            .get(next)
            .map_or(4, |(a, _)| a.wrapping_sub(address));
        match address % 4 {
            0 if room >= 4 => 4,
            0 | 2 if room >= 2 => 2,
            _ => 1,
        }
    }
}

/// How to read the instructions of a file, by its machine and the words of all -M
/// options. A message tells of each word that is not known.
fn machine(v: &View) -> Result<Machine> {
    let given: Vec<_> =
        v.a.0
            .options
            .iter()
            .filter(|o| o.name == "disassembler-options")
            .filter_map(|o| o.value)
            .map(|v| v.to_string_lossy())
            .collect();
    let text = given.join(",");
    let words = text.split(',').filter(|w| !w.is_empty());
    let unknown = |word: &str| {
        // The rest of the words come along, as the reference writes it.
        let at = word.as_ptr() as usize - text.as_ptr() as usize;
        bu_sys::eprintln!("objdump: unrecognised disassembler option: {}", &text[at..])
    };
    match v.machine {
        183 => {
            let mut options = bu_a64::Options {
                aliases: true,
                notes: false,
            };
            for word in words {
                match word {
                    "aliases" => options.aliases = true,
                    "no-aliases" => options.aliases = false,
                    "notes" => options.notes = true,
                    "no-notes" => options.notes = false,
                    _ => unknown(word),
                }
            }
            Ok(Machine::A64(options))
        }
        40 => {
            use bu_a32::Names;
            let (mut names, mut thumb) = (Names::Gcc, None);
            for word in words {
                match word {
                    "reg-names-gcc" => names = Names::Gcc,
                    "reg-names-raw" => names = Names::Raw,
                    "reg-names-std" => names = Names::Std,
                    "reg-names-apcs" => names = Names::Apcs,
                    "reg-names-atpcs" => names = Names::Atpcs,
                    "reg-names-special-atpcs" => names = Names::SpecialAtpcs,
                    "force-thumb" => thumb = Some(true),
                    "no-force-thumb" => thumb = None,
                    _ => unknown(word),
                }
            }
            Ok(Machine::A32 { names, thumb })
        }
        machine @ (3 | 6 | 62) => {
            let mut options = bu_x86::Options {
                bits: if machine == 62 { 64 } else { 32 },
                intel: false,
                swapped: true,
                suffix: false,
                data: None,
                address: None,
            };
            let name = v.a.get("architecture").unwrap_or_default();
            match name.split(|b| *b == b':').next() {
                Some(b"i8086") => options.bits = 16,
                Some(b"i386") if name.starts_with(b"i386:x") => options.bits = 64,
                Some(b"i386") => options.bits = 32,
                _ => {}
            }
            options.intel = name.ends_with(b":intel");
            for word in words {
                match word {
                    "x86-64" | "i386" | "i8086" => {
                        options.bits = match word {
                            "x86-64" => 64,
                            "i386" => 32,
                            _ => 16,
                        };
                        options.data = None;
                        options.address = None;
                    }
                    "att" => (options.intel, options.swapped) = (false, true),
                    "intel" => (options.intel, options.swapped) = (true, false),
                    "att-mnemonic" => (options.intel, options.swapped) = (false, true),
                    "intel-mnemonic" => options.swapped = false,
                    "addr64" => options.address = Some(64),
                    "addr32" => options.address = Some(32),
                    "addr16" => options.address = Some(16),
                    "data32" => options.data = Some(32),
                    "data16" => options.data = Some(16),
                    "suffix" => options.suffix = true,
                    "amd64" | "intel64" => {}
                    _ => unknown(word),
                }
            }
            Ok(Machine::X86(options))
        }
        _ => Err(bad("disassembly is available for Arm and x86 only")),
    }
}

/// How to color, by the word that an option takes.
pub fn colors(a: &Args, option: &str, word: Option<&[u8]>) -> Result<Colors> {
    Ok(match (option, word) {
        ("visualize-jumps", None) | (_, Some(b"off")) => Colors::Off,
        ("visualize-jumps", Some(b"color")) | ("disassembler-color", Some(b"on")) => Colors::Basic,
        ("visualize-jumps", Some(b"extended-color")) => Colors::Extended,
        ("disassembler-color", Some(b"extended")) => Colors::Extended,
        ("disassembler-color", Some(b"terminal")) => {
            if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                Colors::Basic
            } else {
                Colors::Off
            }
        }
        _ => return Err(refused(a, option, "unrecognized argument")),
    })
}

/// The instruction width of --insn-width, which the reference limits too.
pub fn width(a: &Args) -> Result<Option<usize>> {
    let Some(text) = a.get("insn-width") else {
        return Ok(None);
    };
    match bu_elf::debug::number(text) {
        n @ 1..=49 => Ok(Some(n as usize)),
        _ => Err(bad("error: instruction width must be in the range 1 to 49")),
    }
}

impl<'a, 'v> Code<'a, 'v> {
    pub fn new(v: &'v View<'a, 'v>, source: Option<Source<'v>>) -> Result<Self> {
        let a = v.a;
        let jumps = match a.0.options.iter().rfind(|o| o.name == "visualize-jumps") {
            None => None,
            Some(o) if o.value.is_some_and(|v| v == "off") => None,
            Some(o) => {
                let word = o.value.map(|v| v.as_encoded_bytes());
                Some(colors(a, "visualize-jumps", word)?)
            }
        };
        let machine = machine(v)?;
        Ok(Self {
            v,
            labels: Labels::new(v)?,
            source,
            all: a.has("disassemble-all"),
            zeros: a.has("disassemble-zeroes"),
            raw: match a.last(&["show-raw-insn", "no-show-raw-insn"]) {
                Some(name) => name == "show-raw-insn",
                None => !a.has("prefix-addresses"),
            },
            prefix: a.has("prefix-addresses"),
            addresses: !a.has("no-addresses"),
            offsets: a.has("file-offsets"),
            every: a.has("show-all-symbols"),
            wide: a.has("wide"),
            big: match a.last(&["endian", "E"]) {
                Some(option) => a.get(option).is_some_and(|v| v == b"B" || v == b"big"),
                None => v.machine == 40 && !v.e.layout.little,
            },
            // EF_ARM_BE8 says that instructions are stored low byte first all the same.
            big_code: v.machine == 40
                && match a.last(&["endian", "E"]) {
                    Some(option) => a.get(option).is_some_and(|v| v == b"B" || v == b"big"),
                    None => !v.e.layout.little,
                }
                && v.e.flags & 0x0080_0000 == 0,
            fixes: a.has("reloc") || a.has("dynamic-reloc"),
            width: width(a)?.unwrap_or(match machine {
                Machine::A64(_) | Machine::A32 { .. } => 4,
                Machine::X86(_) => 7,
            }),
            only: a.get("disassemble").filter(|name| !name.is_empty()),
            jumps,
            colors: match a.get("disassembler-color") {
                None => Colors::Off,
                word => colors(a, "disassembler-color", word)?,
            },
            machine,
            unit: 1,
        })
    }

    pub fn run(&mut self, w: &mut dyn Write) -> Result {
        let v = self.v;
        let versions = v.e.versions().map_err(bad)?;
        for (index, s) in v.e.sections.iter().enumerate() {
            let code = s.flags & 4 != 0;
            let wanted = if v.a.has("section") {
                v.selected(s.name) && (self.all || s.kind != 8)
            } else if self.all {
                s.kind != 8
            } else {
                code && s.kind != 8
            };
            if !crate::shown(s) || !wanted || s.size == 0 {
                continue;
            }
            let data = if s.kind == 8 {
                if s.size > LIMIT {
                    return Err(bad("the section is too large to disassemble"));
                }
                Cow::Owned(vec![0; s.size as usize])
            } else {
                v.e.contents(index).map_err(bad)?
            };
            self.section(index, &data, &versions, w)?;
        }
        Ok(())
    }

    fn section(
        &mut self,
        index: usize,
        data: &[u8],
        versions: &Versions,
        w: &mut dyn Write,
    ) -> Result {
        let v = self.v;
        let s = &v.e.sections[index];
        let base = v.base(s);
        let end = base.saturating_add(data.len() as u64);
        let (mut at, stop) = (base.max(v.lo), end.min(v.hi));
        if at >= stop {
            return Ok(());
        }
        let digits = (stop.checked_ilog(16).unwrap_or(0) as usize + 1) / 4 * 4 + 4;
        let part = Part {
            index,
            data,
            base,
            digits,
            fixes: self.relocations(index, versions)?,
            map: self.map(index)?,
        };
        write!(w, "\nDisassembly of section ")?;
        w.write_all(s.name)?;
        writeln!(w, ":")?;
        // With --disassemble=SYMBOL, the end of what the symbol covers.
        let mut until = if self.only.is_some() { 0 } else { stop };
        while at < stop {
            let next = self.labels.next(index, at).map_or(stop, |a| a.min(stop));
            if until <= at {
                let here = self.labels.find(v, at, index, true).and_then(|p| p.label);
                if let Some(l) = here.filter(|l| l.value == at && Some(&*l.name) == self.only) {
                    until = self.reach(l, next, stop);
                }
            }
            if at < until {
                self.chunk(&part, at, next.min(until), w)?
            }
            at = next;
        }
        Ok(())
    }

    /// Where --disassemble=SYMBOL stops: at the end of a sized function, before the
    /// function after an unsized one, and before the next symbol otherwise.
    fn reach(&self, l: &Label, next: u64, stop: u64) -> u64 {
        if l.class != Class::Function {
            return next;
        }
        if l.size > 0 {
            return l.value.saturating_add(l.size).min(stop);
        }
        self.labels
            .from(l.section, l.value)
            .find(|n| n.value > l.value && n.class == Class::Function)
            .map_or(stop, |n| n.value.min(stop))
    }

    /// The mapping symbols of a section. -D reads everything as code, and -d, when told
    /// to show a section that holds none, reads it as data.
    fn map(&self, index: usize) -> Result<Vec<(u64, Contents)>> {
        let e = self.v.e;
        let arm = e.machine == 40;
        if self.all && !arm {
            return Ok(vec![(0, Contents::Code)]);
        }
        if !self.all && e.sections[index].flags & 4 == 0 {
            return Ok(vec![(0, Contents::Data)]);
        }
        let mut map = Vec::new();
        if let Some(table) = e.sections.iter().find(|s| s.kind == 2) {
            for s in e.symbols(table).map_err(bad)? {
                if usize::from(s.shndx) == index && s.mapping() {
                    let kind = match s.name.get(1) {
                        Some(b'd') if !self.all => Contents::Data,
                        Some(b't') if arm => Contents::Thumb,
                        _ => Contents::Code,
                    };
                    map.push((s.value.wrapping_add(self.v.adjust), kind))
                }
            }
        }
        map.sort_by_key(|(a, _)| *a);
        Ok(map)
    }

    fn relocations(&self, index: usize, versions: &Versions) -> Result<Vec<Fix>> {
        let e = self.v.e;
        let linked = e.kind != 1;
        let mut fixes = Vec::new();
        for table in &e.sections {
            let ours = if linked {
                table.flags & 2 != 0
            } else {
                table.info as usize == index
            };
            if !matches!(table.kind, 4 | 9) || !ours {
                continue;
            }
            for r in e.relocations(table).map_err(bad)? {
                let undefined = r.symbol.as_ref().is_none_or(|s| s.shndx == 0);
                let value = r.symbol.as_ref().map_or(0, |s| s.start(e.machine));
                fixes.push(Fix {
                    address: r.offset.wrapping_add(self.v.adjust),
                    kind: older_name(e.machine, r.code).unwrap_or(r.kind),
                    name: names::relocated(e, versions, &r),
                    addend: r.addend.unwrap_or(0),
                    value: (!undefined).then(|| value.wrapping_add(self.v.adjust)),
                    named: r.symbol.is_some(),
                })
            }
        }
        fixes.sort_by_key(|f| f.address);
        Ok(fixes)
    }

    /// The bytes from one symbol to the next.
    fn chunk(&mut self, part: &Part, start: u64, stop: u64, w: &mut dyn Write) -> Result {
        let v = self.v;
        let object = !self.all
            && !self.every
            && self
                .labels
                .find(v, start, part.index, true)
                .and_then(|p| p.label)
                .is_some_and(|l| l.class == Class::Object && l.value <= start);
        if !self.prefix {
            self.heading(part, start, w)?
        }
        let art = match self.jumps {
            Some(colors) if !object => Some(self.art(part, start, stop, colors)),
            _ => None,
        };
        let mut at = start;
        while at < stop {
            let rest = part
                .bytes(at, (stop - at) as usize)
                .ok_or_else(|| bad("the section is truncated"))?;
            let zeros = rest.iter().take_while(|b| **b == 0).count();
            let last = zeros == rest.len();
            if !self.zeros && (zeros >= 8 || last && zeros < 3) {
                let skip = if last { zeros } else { zeros & !3 };
                writeln!(w, "\t...")?;
                if self.fixes(part, at, at + skip as u64, w)? && self.wide {
                    writeln!(w)?
                }
                at += skip as u64;
                continue;
            }
            if let Some(source) = &mut self.source {
                source.show(v, &self.labels, part.index, at, w)?
            }
            let unit = if object { None } else { self.read(part, at)? };
            let size = unit.as_ref().map_or(rest.len().min(ROW), |u| u.size);
            self.start(part, at, w)?;
            let Some(bytes) = part.bytes(at, size) else {
                writeln!(w, "Address {at:#x} is out of bounds.\n")?;
                return Ok(());
            };
            if let Some(art) = &art {
                write!(w, "{}", art.row(at))?
            }
            if let Some(unit) = unit {
                self.unit = unit.group;
                let line = if self.wide {
                    self.width.max(size)
                } else {
                    self.width
                };
                let row = |from: usize, w: &mut dyn Write| {
                    self.raw(part, at, from..size.min(from + line), stop, unit.kind, w)
                };
                if self.raw {
                    row(0, w)?;
                    write!(w, "\t")?
                }
                self.unit(part, at, &unit.tokens, w)?;
                if self.raw {
                    for from in (line..size).step_by(line) {
                        writeln!(w)?;
                        self.start(part, at + from as u64, w)?;
                        if let Some(art) = &art {
                            write!(w, "{}", art.rest(at))?
                        }
                        row(from, w)?;
                    }
                }
            } else {
                self.object(bytes, w)?
            }
            if !self.wide {
                writeln!(w)?
            }
            self.fixes(part, at, at + size as u64, w)?;
            if self.wide {
                writeln!(w)?
            }
            at += size as u64;
        }
        Ok(())
    }

    /// The line that names the symbol at the start of a chunk.
    fn heading(&self, part: &Part, at: u64, w: &mut dyn Write) -> Result {
        let v = self.v;
        writeln!(w)?;
        let exact: Vec<_> = self
            .labels
            .from(part.index, at)
            .take_while(|l| self.every && l.value == at)
            .collect();
        for i in 0..exact.len().max(1) {
            if self.addresses {
                write!(w, "{at:0width$x} ", width = v.e.digits())?
            }
            match exact.get(i) {
                Some(l) => {
                    write!(w, "<")?;
                    w.write_all(&self.v.names.show(&l.name))?;
                    write!(w, ">")?;
                }
                None => self.place(part, at, w)?,
            }
            self.offset(part, at, w)?;
            writeln!(w, ":")?;
        }
        Ok(())
    }

    /// "<name+0x10>", in color if it is part of an instruction.
    fn place(&self, part: &Part, at: u64, w: &mut dyn Write) -> Result {
        match self.labels.find(self.v, at, part.index, true) {
            Some(p) => self.name(&p, None, w),
            None => Ok(()),
        }
    }
    fn name(&self, p: &Place, ink: Option<Ink>, w: &mut dyn Write) -> Result {
        let ink = |style, text: &[u8], w: &mut dyn Write| match ink {
            Some(ink) => self.ink(ink.unwrap_or(style), text, w),
            None => w.write_all(text),
        };
        ink(Style::Text, b"<", w)?;
        let versioned = p.label.is_some_and(|l| l.versioned);
        let version = p.name.iter().position(|b| *b == b'@' && versioned);
        let (name, version) = p.name.split_at(version.unwrap_or(p.name.len()));
        ink(Style::Symbol, &self.v.names.show(name), w)?;
        if !version.is_empty() {
            ink(Style::Symbol, version, w)?
        }
        if p.offset != 0 {
            let sign: &[u8] = if p.before { b"-0x" } else { b"+0x" };
            ink(Style::Immediate, sign, w)?;
            ink(Style::Immediate, format!("{:x}", p.offset).as_bytes(), w)?;
        }
        ink(Style::Text, b">", w)
    }

    /// How far a place is from its name.
    fn distance(&self, by: u64, all: Ink, w: &mut dyn Write) -> Result {
        if by == 0 {
            return Ok(());
        }
        let before = (by as i64) < 0;
        let (sign, by): (&[u8], _) = if before {
            (b"-0x", by.wrapping_neg())
        } else {
            (b"+0x", by)
        };
        let style = all.unwrap_or(Style::Immediate);
        self.ink(style, sign, w)?;
        self.ink(style, format!("{by:x}").as_bytes(), w)
    }

    fn offset(&self, part: &Part, at: u64, w: &mut dyn Write) -> Result {
        if self.offsets {
            let offset = self.v.e.sections[part.index].offset;
            let offset = offset.wrapping_add(at).wrapping_sub(part.base);
            write!(w, " (File Offset: {offset:#x})")?
        }
        Ok(())
    }

    /// What goes before an instruction: its address, or its place in full.
    fn start(&self, part: &Part, at: u64, w: &mut dyn Write) -> Result {
        if !self.addresses {
            return write!(w, "\t");
        }
        if !self.prefix {
            return write!(w, "{at:width$x}:\t", width = part.digits);
        }
        let width = self.v.e.digits();
        if self.labels.is_empty() {
            return write!(w, "0x{at:0width$x} ");
        }
        write!(w, "{at:0width$x} ")?;
        self.place(part, at, w)?;
        self.offset(part, at, w)?;
        write!(w, " ")
    }

    /// The rest of an instruction's encoding, padded to the width of a line.
    fn raw(
        &self,
        part: &Part,
        at: u64,
        rest: std::ops::Range<usize>,
        stop: u64,
        kind: Contents,
        w: &mut dyn Write,
    ) -> Result {
        let width = self.width.max(self.unit);
        for j in rest.clone().step_by(self.unit) {
            let place = at + j as u64;
            let whole = place + self.unit as u64 <= stop;
            if let Some(bytes) = part.bytes(place, self.unit).filter(|_| whole) {
                self.hex(bytes, kind, w)?
            }
            write!(w, " ")?
        }
        let missing = width.saturating_sub(rest.end).div_ceil(self.unit);
        field(w, b"", missing * (2 * self.unit + 1))
    }

    /// A unit as one number.
    fn hex(&self, bytes: &[u8], kind: Contents, w: &mut dyn Write) -> Result {
        let mut digits = [0; 8];
        let text = &mut digits[..2 * bytes.len()];
        let digit = |n: u8| b"0123456789abcdef"[usize::from(n)];
        for (i, b) in self.value(bytes, kind).to_be_bytes()[4 - bytes.len()..]
            .iter()
            .enumerate()
        {
            text[2 * i] = digit(b >> 4);
            text[2 * i + 1] = digit(b & 15);
        }
        w.write_all(text)
    }

    fn value(&self, bytes: &[u8], kind: Contents) -> u32 {
        let join = |n, b: &u8| n << 8 | u32::from(*b);
        let big = match kind {
            Contents::Data => self.big,
            _ => self.big_code,
        };
        if big {
            bytes.iter().fold(0, join)
        } else {
            bytes.iter().rev().fold(0, join)
        }
    }

    /// A line of a data object: its bytes in units, and as text.
    fn object(&self, bytes: &[u8], w: &mut dyn Write) -> Result {
        if self.raw {
            for unit in bytes.chunks(self.unit) {
                if unit.len() == self.unit {
                    self.hex(unit, Contents::Data, w)?
                }
                write!(w, " ")?
            }
            for _ in (bytes.len()..ROW).step_by(self.unit) {
                field(w, b"", 2 * self.unit + 1)?
            }
            write!(w, "    ")?;
        }
        for &b in bytes {
            w.write_all(&[if (32..127).contains(&b) { b } else { b'.' }])?
        }
        Ok(())
    }

    /// The instruction or the data at an address. None means that the bytes end first.
    fn read(&self, part: &Part, at: u64) -> Result<Option<Unit>> {
        let word = |style, text: String| Token::Text(style, text.into());
        let (kind, size) = part.contents(at);
        if kind == Contents::Data {
            let value = part.bytes(at, size).map_or(0, |b| self.value(b, kind));
            let name = match size {
                4 => ".word\t",
                2 => ".short\t",
                _ => ".byte\t",
            };
            return Ok(Some(Unit {
                kind,
                size,
                group: size,
                tokens: vec![
                    word(Style::SubMnemonic, name.into()),
                    word(
                        Style::Immediate,
                        format!("0x{value:0width$x}", width = size * 2),
                    ),
                ],
                jump: None,
            }));
        }
        let undefined = |digits: usize, value: u32| {
            let text = format!("@ <UNDEFINED> instruction: 0x{value:0digits$x}");
            vec![word(Style::Text, "\t\t".into()), word(Style::Comment, text)]
        };
        let (size, group, tokens, branch) = match self.machine {
            Machine::A32 { names, thumb } if thumb.unwrap_or(kind == Contents::Thumb) => {
                let half = |at| {
                    part.bytes(at, 2)
                        .map(|b| self.value(b, Contents::Thumb) as u16)
                };
                let first = half(at).unwrap_or(0);
                let long = bu_a32::is_long(first);
                let second = half(at + 2).filter(|_| long);
                let size = if long { 4 } else { 2 };
                // An IT block reaches four instructions, and what is before those tells
                // where they start.
                let back = at - part.start(at);
                let before = |n| ((at - back.min(n)) & !1..at).step_by(2).filter_map(half);
                let block = before(16)
                    .any(|half| half >> 8 == 0xbf)
                    .then(|| before(64).collect::<Vec<u16>>())
                    .and_then(|before| bu_a32::block(&before));
                match bu_a32::thumb(first, second.unwrap_or(0), at, block, names) {
                    Some(inst) => (size, 2, inst.tokens, inst.branch),
                    None => {
                        let value = second.map_or(u32::from(first), |second| {
                            u32::from(first) << 16 | u32::from(second)
                        });
                        (size, 2, undefined(size * 2, value), None)
                    }
                }
            }
            Machine::A32 { names, .. } => {
                let value = part.bytes(at, 4).map_or(0, |b| self.value(b, kind));
                match bu_a32::arm(value, at, names) {
                    Some(inst) => (4, 4, inst.tokens, inst.branch),
                    None => (4, 4, undefined(8, value), None),
                }
            }
            Machine::A64(options) => {
                let value = part.bytes(at, 4).map_or(0, |b| self.value(b, kind));
                let (tokens, branch) = match bu_a64::decode(value, at, options) {
                    Some(inst) => (inst.tokens, inst.branch),
                    None => (
                        vec![
                            word(Style::SubMnemonic, ".inst\t".into()),
                            word(Style::Immediate, format!("0x{value:08x}")),
                            word(Style::Comment, " ; undefined".into()),
                        ],
                        None,
                    ),
                };
                (4, 4, tokens, branch)
            }
            Machine::X86(options) => {
                let from = at.wrapping_sub(part.base) as usize;
                let code = part.data.get(from..).unwrap_or_default();
                match bu_x86::decode(code, at, options) {
                    Some(inst) => (inst.size, 1, inst.tokens, inst.branch),
                    None => (
                        1,
                        1,
                        vec![
                            word(Style::SubMnemonic, ".byte ".into()),
                            word(
                                Style::Immediate,
                                match code[0] {
                                    0 => "0".into(),
                                    byte => format!("{byte:#x}"),
                                },
                            ),
                        ],
                        None,
                    ),
                }
            }
        };
        Ok(Some(Unit {
            kind,
            size,
            group,
            tokens,
            jump: branch.map(|b| b.target),
        }))
    }

    fn unit(&self, part: &Part, at: u64, tokens: &[Token], w: &mut dyn Write) -> Result {
        for token in tokens {
            match token {
                Token::Text(style, text) => self.ink(*style, text.as_bytes(), w)?,
                Token::Target(target) => self.target(part, at, *target, None, w)?,
                Token::Note(target) => self.target(part, at, *target, Some(Style::Comment), w)?,
            }
        }
        Ok(())
    }

    /// The address that an instruction refers to. In an unlinked object the relocation
    /// tells it, and the name if another file defines the symbol.
    /// `all` is a color for all of it.
    fn target(&self, part: &Part, at: u64, target: u64, all: Ink, w: &mut dyn Write) -> Result {
        let (target, name) = self.resolve(part, at, target);
        let target = if self.v.e.layout.address_size() == 4 {
            target & 0xffff_ffff
        } else {
            target
        };
        if self.labels.is_empty() && name.is_none() {
            // Without symbols there is nothing to go by.
            let style = all.unwrap_or(Style::Address);
            let width = if self.prefix { self.v.e.digits() } else { 0 };
            if self.addresses {
                self.ink(style, b"0x", w)?;
                self.ink(style, format!("{target:0width$x}").as_bytes(), w)?;
            }
            return self.offset(part, target, w);
        }
        if self.addresses {
            let text = if self.prefix {
                format!("{target:0width$x}", width = self.v.e.digits())
            } else {
                format!("{target:x}")
            };
            self.ink(all.unwrap_or(Style::Address), text.as_bytes(), w)?;
        }
        if let Some((name, value)) = name {
            if self.addresses {
                self.ink(all.unwrap_or(Style::Text), b" ", w)?
            }
            self.ink(all.unwrap_or(Style::Text), b"<", w)?;
            let version = name.iter().position(|b| *b == b'@').unwrap_or(name.len());
            let (name, version) = name.split_at(version);
            self.ink(all.unwrap_or(Style::Symbol), &self.v.names.show(name), w)?;
            if !version.is_empty() {
                self.ink(all.unwrap_or(Style::Symbol), version, w)?
            }
            self.distance(target.wrapping_sub(value.unwrap_or(target)), all, w)?;
            self.ink(all.unwrap_or(Style::Text), b">", w)?;
        } else if let Some(p) = self.labels.find(self.v, target, part.index, false) {
            if self.addresses {
                self.ink(all.unwrap_or(Style::Text), b" ", w)?
            }
            self.name(&p, Some(all), w)?;
            let others = self
                .labels
                .from(part.index, target)
                .take_while(|l| self.every && l.value == target && target != 0);
            for l in others.skip(1) {
                write!(w, ",\n\t<")?;
                self.ink(Style::Symbol, &self.v.names.show(&l.name), w)?;
                write!(w, ">")?;
            }
        }
        self.offset(part, target, w)
    }

    fn resolve<'p>(&self, part: &'p Part, at: u64, target: u64) -> (u64, Named<'p>) {
        let find = |address| {
            let i = part.fixes.partition_point(|f| f.address < address);
            part.fixes
                .get(i)
                .filter(|f| f.address == address && f.named)
        };
        if self.v.e.kind == 1 {
            // The relocation of an x86 instruction is somewhere within it.
            match find(at).filter(|_| matches!(self.v.machine, 40 | 183)) {
                Some(f) => match f.value {
                    Some(value) => (value, None),
                    None => (0, Some((&f.name, None))),
                },
                None => (target, None),
            }
        } else {
            // A slot that the dynamic linker fills goes by the name of its symbol, unless
            // the file is stripped.
            let slot = find(target).filter(|_| !self.labels.dynamic);
            (target, slot.map(|f| (&*f.name, f.value)))
        }
    }

    fn art(&self, part: &Part, start: u64, stop: u64, colors: Colors) -> Art {
        let mut jumps = Vec::new();
        let mut at = start;
        while at < stop {
            let Ok(Some(unit)) = self.read(part, at) else {
                break;
            };
            if let Some(target) = unit.jump {
                let (target, name) = self.resolve(part, at, target);
                if name.is_none() && (start..stop).contains(&target) {
                    jumps.push((at, target))
                }
            }
            at += unit.size as u64;
        }
        Art::new(jumps.into_iter(), colors)
    }

    /// The relocations of the bytes just shown. True if there are any.
    fn fixes(&self, part: &Part, from: u64, to: u64, w: &mut dyn Write) -> Result<bool> {
        let mut any = false;
        if !self.fixes {
            return Ok(any);
        }
        for f in part
            .fixes
            .iter()
            .filter(|f| (from..to).contains(&f.address))
        {
            any = true;
            write!(w, "{}", if self.wide { "\t" } else { "\t\t\t" })?;
            if self.addresses {
                write!(w, "{:x}: ", f.address)?
            }
            write!(w, "{}\t", f.kind)?;
            w.write_all(&self.v.names.show(&f.name))?;
            if f.addend != 0 {
                let sign = if f.addend < 0 { '-' } else { '+' };
                write!(w, "{sign}{:#x}", f.addend.unsigned_abs())?
            }
            if !self.wide {
                writeln!(w)?
            }
        }
        Ok(any)
    }

    fn ink(&self, style: Style, text: &[u8], w: &mut dyn Write) -> Result {
        let (basic, extended) = match style {
            Style::Text => (0, 0),
            Style::Mnemonic | Style::SubMnemonic => (33, 142),
            Style::Register => (34, 27),
            Style::Immediate | Style::Address => (35, 134),
            Style::Symbol => (32, 40),
            Style::Comment => (0, 250),
        };
        let (start, code) = match self.colors {
            Colors::Off => ("", 0),
            Colors::Basic => ("", basic),
            Colors::Extended => ("38;5;", extended),
        };
        if code == 0 {
            return w.write_all(text);
        }
        write!(w, "\x1b[{start}{code}m")?;
        w.write_all(text)?;
        write!(w, "\x1b[0m")
    }
}
