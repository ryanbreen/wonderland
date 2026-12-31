//! How to unwind the frames of 32-bit Arm functions: the index table, and the instructions
//! that it holds or points to ("Exception Handling ABI for the Arm Architecture", sections
//! "The top-level exception handling architecture" and "Frame unwinding instructions").
use super::*;

const INDEX: u32 = 0x7000_0001;

pub(super) fn report(v: &View, w: &mut dyn Write) -> Result {
    match v.e.machine {
        machine::ARM => {}
        3 | 6 | 62 | 180 | 181 => {
            return writeln!(w, "No processor specific unwind information to decode")
        }
        _ => {
            return writeln!(
                w,
                "\nThe decoding of unwind sections for machine type {} is not currently supported.",
                machine::name(v.e)
            )
        }
    }
    let mut functions = Vec::new();
    if let Some(table) = v.e.sections.iter().find(|s| s.kind == 2) {
        functions = v.e.symbols(table).map_err(bad)?;
        // The low bit of a function's value says that it is Thumb code.
        functions.retain(|s| s.kind() == 2 && s.shndx != 0 && !s.name.is_empty());
        functions.iter_mut().for_each(|s| s.value &= !1);
        functions.sort_by_key(|s| s.value);
    }
    let mut tables = Tables {
        v,
        functions,
        moves: Vec::new(),
    };
    let mut found = false;
    for (i, s) in v.e.sections.iter().enumerate() {
        if s.kind == INDEX {
            found = true;
            tables.section(i, w)?;
        }
    }
    if !found {
        writeln!(w, "\nThere are no unwind sections in {}.", v.file())?;
    }
    Ok(())
}

struct Tables<'a, 'e> {
    v: &'e View<'a, 'e>,
    functions: Vec<bu_elf::Symbol<'a>>,
    moves: Vec<(usize, Vec<bu_elf::Relocation<'a>>)>,
}
/// Where a word points to.
struct Aim<'a> {
    address: u64,
    /// The section and the name of the symbol that a relocation names.
    symbol: Option<(usize, &'a [u8])>,
}

impl<'a> Tables<'a, '_> {
    fn section(&mut self, index: usize, w: &mut dyn Write) -> Result {
        let s = &self.v.e.sections[index];
        let count = s.data.len() / 8;
        self.v.title(w, "Unwind section", "unwind section")?;
        w.write_all(s.name)?;
        let word = symbols::entries(count);
        writeln!(w, "' at offset {:#x} contains {count} {word}:", s.offset)?;
        let (e, data) = (self.v.e, s.data);
        for i in 0..count {
            writeln!(w)?;
            let function = self.aim(index, i * 8)?;
            self.place(&function, w)?;
            write!(w, ": ")?;
            let word = e.layout.word(data, i * 8 + 4);
            if word == 1 {
                writeln!(w, "0x1 [cantunwind]")?;
            } else if word >> 31 != 0 {
                writeln!(w, "{word:#x}")?;
                self.compact(word, &[], w)?;
            } else {
                let table = self.aim(index, i * 8 + 4)?;
                writeln!(w, "@{:#x}", table.address)?;
                self.table(&table, w)?;
            }
        }
        writeln!(w)
    }

    /// The place that the word at `offset` of a section points to, from itself.
    fn aim(&mut self, index: usize, offset: usize) -> Result<Aim<'a>> {
        let e = self.v.e;
        let s = &e.sections[index];
        let word = e.layout.word(s.data, offset);
        // The offset has 31 bits, the highest of them its sign.
        let near = ((word << 1) as i32 >> 1) as i64 as u64;
        if !self.moves.iter().any(|m| m.0 == index) {
            let mut rows = Vec::new();
            for r in &e.sections {
                if matches!(r.kind, 4 | 9) && r.info as usize == index {
                    rows.extend(e.relocations(r).map_err(bad)?);
                }
            }
            rows.retain(|r| r.code == 42); // R_ARM_PREL31
            rows.sort_by_key(|r| r.offset);
            self.moves.push((index, rows));
        }
        let rows = &self.moves.iter().find(|m| m.0 == index).unwrap().1;
        let at = s.addr.wrapping_add(offset as u64);
        let target = if e.kind == 1 { offset as u64 } else { at };
        let found = rows.binary_search_by_key(&target, |r| r.offset).ok();
        Ok(match found.and_then(|i| rows[i].symbol.as_ref()) {
            Some(symbol) => Aim {
                address: near.wrapping_add(symbol.value),
                symbol: Some((usize::from(symbol.shndx), symbol.name)),
            },
            None => Aim {
                address: near.wrapping_add(at),
                symbol: None,
            },
        })
    }

    /// Write an address, and the function that it is in.
    fn place(&self, aim: &Aim, w: &mut dyn Write) -> Result {
        write!(w, "{:#x}", aim.address)?;
        let near = match aim.symbol {
            // A relocatable file has no addresses yet, only the names of what it lacks.
            Some((0, name)) => Some((name, 0)),
            Some(_) => None,
            None => self.function(aim.address),
        };
        if let Some((name, offset)) = near {
            write!(w, " <")?;
            w.write_all(&self.v.names.show(name))?;
            if offset != 0 {
                write!(w, "+{offset:#x}")?;
            }
            write!(w, ">")?;
        }
        Ok(())
    }
    fn function(&self, address: u64) -> Option<(&'a [u8], u64)> {
        let address = address & !1;
        let end = self.functions.partition_point(|s| s.value <= address);
        let value = self.functions[..end].last()?.value;
        let first = self.functions.partition_point(|s| s.value < value);
        Some((self.functions[first].name, address - value))
    }

    fn table(&mut self, aim: &Aim, w: &mut dyn Write) -> Result {
        let e = self.v.e;
        let address = aim.address;
        let holds = |s: &Section| {
            let offset = address.checked_sub(s.addr);
            offset.is_some_and(|n| n < s.data.len() as u64)
        };
        let index = match aim.symbol {
            Some((index, _)) if e.sections.get(index).is_some_and(holds) => Some(index),
            _ => e.sections.iter().position(holds),
        };
        let found = index.map(|i| (i, (address - e.sections[i].addr) as usize));
        let Some((index, start)) = found.filter(|(i, n)| e.sections[*i].data.len() - n >= 4) else {
            self.v.failed.set(true);
            return debug::warn(
                "readelf",
                w,
                format!("Could not locate .ARM.extab section containing {address:#x}."),
            );
        };
        let data = e.sections[index].data;
        let word = e.layout.word(data, start);
        let rest = &data[start + 4..];
        if word >> 31 != 0 {
            return self.compact(word, rest, w);
        }
        let routine = self.aim(index, start)?;
        write!(w, "  Personality routine: ")?;
        self.place(&routine, w)?;
        writeln!(w)?;
        let name = match routine.symbol {
            Some((_, name)) => name,
            None => self.function(routine.address).map_or(&b""[..], |f| f.0),
        };
        // The routines of GCC keep the instructions in the form of index 1.
        let known = name.strip_prefix(b"__").and_then(|n| {
            let n = n.strip_suffix(b"_personality_v0")?;
            Some(matches!(n, b"gcc" | b"gxx" | b"gcj" | b"gnu_objc"))
        });
        if known == Some(true) && rest.len() >= 4 {
            let word = e.layout.word(rest, 0);
            let more = (word >> 24) as usize;
            self.instructions(word, 3, more, &rest[4..], w)?;
        }
        Ok(())
    }

    /// The form that names one of the three routines of the ABI by its number.
    fn compact(&self, word: u32, rest: &[u8], w: &mut dyn Write) -> Result {
        if word & 0x7000_0000 != 0 {
            let text = format!("Corrupt ARM compact model table entry: {word:x} ");
            debug::warn("readelf", w, text)?;
        }
        let index = word >> 24 & 0x7f;
        writeln!(w, "  Compact model index: {index}")?;
        match index {
            0 => self.instructions(word, 3, 0, rest, w),
            1 | 2 => {
                let more = (word >> 16 & 0xff) as usize;
                self.instructions(word, 2, more, rest, w)
            }
            _ => {
                debug::warn("readelf", w, "Unknown ARM compact model index encountered")?;
                writeln!(w, "  [reserved]")
            }
        }
    }

    /// Decode the last `used` bytes of a word, and then those of `more` words.
    fn instructions(
        &self,
        word: u32,
        used: usize,
        more: usize,
        rest: &[u8],
        w: &mut dyn Write,
    ) -> Result {
        let mut code = word.to_be_bytes()[4 - used..].to_vec();
        for word in rest.chunks_exact(4).take(more) {
            code.extend(self.v.e.layout.word(word, 0).to_be_bytes());
        }
        let mut code = &code[..];
        while !code.is_empty() {
            let (size, text) = instruction(code);
            write!(w, " ")?;
            for b in &code[..size] {
                write!(w, " {b:#04x}")?;
            }
            // One byte leaves room for two. The names of single registers leave none.
            let tight = matches!(code[0], 0xb8..=0xbf | 0xd0..=0xd7);
            let room = if size == 1 && !tight { 6 } else { 1 };
            writeln!(w, "{:room$}{text}", "")?;
            code = &code[size..];
        }
        Ok(())
    }
}

/// The length and the text of the first instruction.
fn instruction(code: &[u8]) -> (usize, String) {
    // A pair of a first register and a count, in the two halves of a byte.
    let range = |letter: &str, first: u8, more: u8| match more {
        0 => format!("pop {{{letter}{first}}}"),
        _ => format!(
            "pop {{{letter}{first}-{letter}{}}}",
            u16::from(first) + u16::from(more)
        ),
    };
    let list = |bits: u16, name: &dyn Fn(u32) -> String| {
        let names: Vec<_> = (0..16).filter(|i| bits >> i & 1 != 0).map(name).collect();
        format!("pop {{{}}}", names.join(", "))
    };
    let register = |i: u32| format!("r{i}");
    let one = |text: String| (1, text);
    let op = code[0];
    match op {
        0..=0x3f => return one(format!("vsp = vsp + {}", (u32::from(op & 63) << 2) + 4)),
        0x40..=0x7f => return one(format!("vsp = vsp - {}", (u32::from(op & 63) << 2) + 4)),
        0x9d | 0x9f => return one("[Reserved]".into()),
        0x90..=0x9f => return one(format!("vsp = r{}", op & 15)),
        0xa0..=0xaf => {
            let link = if op & 8 != 0 { 1 << 14 } else { 0 };
            return one(list(link | ((2 << (op & 7)) - 1) << 4, &register));
        }
        0xb0 => return one("finish".into()),
        0xb4 => return one("pop {ra_auth_code}".into()),
        0xb5 => return one("vsp as modifier for PAC validation".into()),
        0xb8..=0xbf | 0xd0..=0xd7 => return one(range("D", 8, op & 7)),
        0xc0..=0xc5 => return one(range("wR", 10, op & 7)),
        0xb2 => {
            let end = code[1..].iter().position(|b| b & 0x80 == 0);
            let Some(end) = end else {
                return (code.len(), "[Truncated opcode]".into());
            };
            let digits = code[1..end + 2].iter().enumerate();
            let n = digits.fold(0u64, |n, (i, b)| {
                let part = u64::from(b & 127);
                n | part.checked_shl(7 * i as u32).unwrap_or(0)
            });
            let n = n.wrapping_shl(2).wrapping_add(0x204);
            return (end + 2, format!("vsp = vsp + {n}"));
        }
        0x80..=0x8f | 0xb1 | 0xb3 | 0xc6..=0xc9 => {}
        _ => return one("[unsupported opcode]".into()),
    }
    let Some(&second) = code.get(1) else {
        return one("[Truncated opcode]".into());
    };
    let (first, more) = (second >> 4, second & 15);
    let text = match op {
        0x80..=0x8f => match u16::from(op & 15) << 12 | u16::from(second) << 4 {
            0 => "Refuse to unwind".into(),
            bits => list(bits, &register),
        },
        0xb1 | 0xc7 if second == 0 || second >= 16 => "[Spare]".into(),
        0xb1 => list(second.into(), &register),
        0xc7 => list(second.into(), &|i| format!("wCGR{i}")),
        0xc6 => range("wR", first, more),
        0xc8 => range("D", 16 + first, more),
        _ => range("D", first, more),
    };
    (2, text)
}

#[test]
fn every_byte_string_ends() {
    let mut seed = 1u32;
    for _ in 0..20000 {
        let mut code = [0; 6];
        for b in &mut code {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *b = (seed >> 16) as u8;
        }
        let mut rest = &code[..];
        while !rest.is_empty() {
            let (size, text) = instruction(rest);
            assert!(size > 0 && !text.is_empty());
            rest = &rest[size..];
        }
    }
    assert_eq!(instruction(&[0xaa]).1, "pop {r4, r5, r6, r14}");
    assert_eq!(instruction(&[0xb2, 0x84, 2]).1, "vsp = vsp + 1556");
}
