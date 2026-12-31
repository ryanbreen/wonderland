//! The reports on the file as a whole: -f, -p, and -h.
use crate::View;
use bu_elf::{
    cli::*,
    contents::{compression_header, gnu_compression},
    targets,
    versions::Versions,
    Elf, Section,
};
use std::io::Write;

pub fn file(v: &View, w: &mut dyn Write) -> Result {
    let e = v.e;
    let holds = |kinds: [u32; 2]| e.sections.iter().any(|s| kinds.contains(&s.kind));
    let mut flags = 0;
    let mut names = vec![];
    for (mask, label, on) in [
        (1, "HAS_RELOC", e.kind == 1 && holds([4, 9])),
        (2, "EXEC_P", e.kind == 2),
        (16, "HAS_SYMS", holds([2, 11])),
        (64, "DYNAMIC", e.kind == 3),
        (256, "D_PAGED", matches!(e.kind, 2 | 3)),
    ] {
        if on {
            flags |= mask;
            names.push(label)
        }
    }
    writeln!(
        w,
        "architecture: {}, flags 0x{flags:08x}:\n{}\nstart address {:#0width$x}",
        targets::architecture(e),
        names.join(", "),
        e.entry,
        width = e.digits() + 2
    )
}

/// What the flags word says ("ELF for the Arm Architecture", "ELF header"). The bits of a
/// file without a version of the ABI are those of the GNU tools before it.
fn flags(e: &Elf) -> String {
    let set = |bit: u32| e.flags & bit != 0;
    let mut known = 0x21;
    let mut words = Vec::new();
    let mut names = |bits: &[(u32, &'static str)], words: &mut Vec<&'static str>| {
        for &(bit, name) in bits {
            known |= bit;
            if set(bit) {
                words.push(name)
            }
        }
    };
    if e.machine != 40 {
        known = 0;
    } else if e.flags >> 24 == 0 {
        names(&[(4, "[interworking enabled]")], &mut words);
        words.push(if set(8) { "[APCS-26]" } else { "[APCS-32]" });
        words.push(if set(0x400) {
            "[VFP float format]"
        } else {
            "[FPA float format]"
        });
        let rest = [
            (8, ""),
            (0x400, ""),
            (0x10, "[floats passed in float registers]"),
            (0x20, "[position independent]"),
            (0x80, "[new ABI]"),
            (0x100, "[old ABI]"),
            (0x200, "[software FP]"),
        ];
        names(&rest, &mut words);
    } else {
        let sorted = if set(4) {
            "[sorted symbol table]"
        } else {
            "[unsorted symbol table]"
        };
        match e.flags >> 24 {
            1 => {
                words.extend(["[Version1 EABI]", sorted]);
                names(&[(4, "")], &mut words);
            }
            2 => {
                words.extend(["[Version2 EABI]", sorted]);
                let rest = [
                    (4, ""),
                    (8, "[dynamic symbols use segment index]"),
                    (0x10, "[mapping symbols precede others]"),
                ];
                names(&rest, &mut words);
            }
            3 => words.push("[Version3 EABI]"),
            n @ (4 | 5) => {
                if n == 4 {
                    words.push("[Version4 EABI]");
                } else {
                    words.push("[Version5 EABI]");
                    let floats = [(0x200, "[soft-float ABI]"), (0x400, "[hard-float ABI]")];
                    names(&floats, &mut words);
                }
                names(&[(0x80_0000, "[BE8]"), (0x40_0000, "[LE8]")], &mut words);
            }
            _ => words.push("<EABI version unrecognised>"),
        }
    }
    if e.machine == 40 {
        if set(1) {
            words.push("[relocatable executable]")
        }
        if set(0x20) && e.flags >> 24 != 0 {
            words.push("[position independent]")
        }
    }
    if e.flags & 0xff_ffff & !known != 0 {
        words.push("<Unrecognised flag bits set>")
    }
    words.retain(|w| !w.is_empty());
    words.iter().map(|w| format!(" {w}")).collect()
}

pub fn private(v: &View, versions: &Versions, w: &mut dyn Write) -> Result {
    let e = v.e;
    let width = e.digits() + 2;
    if !e.programs.is_empty() {
        writeln!(w, "\nProgram Header:")?
    }
    for p in &e.programs {
        let t = match p.kind {
            1 => "LOAD",
            2 => "DYNAMIC",
            3 => "INTERP",
            4 => "NOTE",
            6 => "PHDR",
            7 => "TLS",
            0x6474e550 => "EH_FRAME",
            0x6474e551 => "STACK",
            0x6474e552 => "RELRO",
            // The rest have their numbers, PT_GNU_PROPERTY among them.
            _ => "",
        };
        let number = format!("{:#x}", p.kind);
        let t = if t.is_empty() { &number } else { t };
        let flags: String = "rwx"
            .chars()
            .enumerate()
            .map(|(i, c)| if p.flags & (4 >> i) != 0 { c } else { '-' })
            .collect();
        writeln!(
            w,
            "{t:>8} off    {:#0width$x} vaddr {:#0width$x} paddr {:#0width$x} align 2**{}
         filesz {:#0width$x} memsz {:#0width$x} flags {flags}",
            p.offset,
            p.addr,
            p.paddr,
            p.align.max(1).ilog2(),
            p.filesz,
            p.memsz
        )?
    }
    // A file of debugging data keeps the segment, but not the table in it.
    let empty = |s: &Section| s.kind == 8 && s.name == b".dynamic";
    let entries = if e.sections.iter().any(empty) {
        Vec::new()
    } else {
        e.dynamic().map_err(bad)?
    };
    if !entries.is_empty() {
        writeln!(w, "\nDynamic Section:")?
    }
    for &(tag, val) in &entries {
        if tag == 0 {
            break;
        }
        match bu_elf::dynamic_tag(tag) {
            "UNKNOWN" => write!(w, "  {tag:<#20x} ")?,
            name => write!(w, "  {name:20} ")?,
        }
        if matches!(tag, 1 | 14 | 15 | 29) {
            w.write_all(bu_elf::string(e.dynstr(&entries).map_err(bad)?, val).map_err(bad)?)?;
            writeln!(w)?
        } else {
            writeln!(w, "{val:#0width$x}")?
        }
    }
    if !versions.definitions.is_empty() {
        writeln!(w, "\nVersion definitions:")?;
        for d in &versions.definitions {
            write!(w, "{} {:#04x} {:#010x} ", d.index, d.flags, d.hash)?;
            w.write_all(d.name)?;
            if !d.parents.is_empty() {
                write!(w, "\n\t")?;
                for (_, parent) in &d.parents {
                    w.write_all(parent)?;
                    write!(w, " ")?;
                }
            }
            writeln!(w)?;
        }
    }
    if !versions.needs.is_empty() {
        writeln!(w, "\nVersion References:")?;
        for need in &versions.needs {
            write!(w, "  required from ")?;
            w.write_all(need.file)?;
            writeln!(w, ":")?;
            for v in &need.requirements {
                write!(w, "    {:#010x} {:#04x} {:02} ", v.hash, v.flags, v.index)?;
                w.write_all(v.name)?;
                writeln!(w)?;
            }
        }
    }
    if matches!(e.machine, 40 | 183) {
        writeln!(w, "private flags = {:#x}:{}", e.flags, flags(e))?
    }
    Ok(())
}

/// Sections whose addresses count bytes, whatever the machine's unit is.
pub fn debugging(s: &Section) -> bool {
    let names: [&[u8]; 6] = [
        b".debug",
        b".zdebug",
        b".gnu.debuglto_.debug_",
        b".gnu.linkonce.wi.",
        b".line",
        b".stab",
    ];
    s.flags & 2 == 0 && (names.iter().any(|n| s.name.starts_with(n)) || s.name == b".gdb_index")
}

pub fn sections(v: &View, w: &mut dyn Write) -> Result {
    let e = v.e;
    let wide = v.a.has("wide");
    let digits = e.digits();
    let listed = || {
        e.sections
            .iter()
            .enumerate()
            .filter(|(_, s)| crate::shown(s))
            .enumerate()
    };
    let column = if wide {
        listed().map(|(_, (_, s))| s.name.len()).max().unwrap_or(0)
    } else {
        0
    }
    .max(13);
    writeln!(
        w,
        "Sections:\nIdx {:column$} Size      {:digits$}  {:digits$}  File off  Algn{}",
        "Name",
        "VMA",
        "LMA",
        if wide { "  Flags" } else { "" }
    )?;
    for (idx, (i, s)) in listed() {
        if !v.selected(s.name) {
            continue;
        }
        let addr = v.base(s);
        let lma = e
            .programs
            .iter()
            .find(|p| p.kind == 1 && s.addr >= p.addr && s.addr - p.addr < p.memsz)
            .map_or(addr, |p| s.addr.wrapping_sub(p.addr).wrapping_add(p.paddr));
        let packed = s.compressed();
        let (size, align) = if let Some((size, _)) = gnu_compression(s.name, s.data) {
            (size, s.align)
        } else if packed {
            let (_, size, align, _) = compression_header(e.layout, s.data).map_err(bad)?;
            (size, align)
        } else {
            (s.size, s.align)
        };
        write!(w, "{idx:3} ")?;
        field(w, &v.names.encode(s.name), column)?;
        write!(
            w,
            " {size:08x}  {addr:0digits$x}  {lma:0digits$x}  {:08x}  2**{}",
            s.offset,
            align.max(1).ilog2()
        )?;
        let (alloc, held) = (s.flags & 2 != 0, s.kind != 8);
        let relocated = e.kind == 1
            && e.sections
                .iter()
                .any(|r| matches!(r.kind, 4 | 9) && r.info as usize == i && r.size > 0);
        let debug = debugging(s);
        let group = s.kind == 17;
        let mut properties = vec![];
        for (on, label) in [
            (held, "CONTENTS"),
            (alloc, "ALLOC"),
            (alloc && held, "LOAD"),
            (relocated, "RELOC"),
            (s.flags & 1 == 0, "READONLY"),
            (s.flags & 4 != 0, "CODE"),
            (s.flags & 6 == 2 && held, "DATA"),
            (debug, "DEBUGGING"),
            (s.flags & 0x8000_0000 != 0, "EXCLUDE"),
            (s.flags & 0x400 != 0, "THREAD_LOCAL"),
            (group, "GROUP"),
            (group, "LINK_ONCE_DISCARD"),
            (debug, "OCTETS"),
            (packed, "COMPRESSED"),
        ] {
            if on {
                properties.push(label)
            }
        }
        writeln!(
            w,
            "{}{}",
            if wide { "  " } else { "\n                  " },
            properties.join(", ")
        )?;
    }
    Ok(())
}
