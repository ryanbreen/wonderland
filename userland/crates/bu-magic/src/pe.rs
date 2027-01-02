//! Microsoft PE Format: images, and COFF object files.
use crate::{date, hex, le16, le32, Input, Match};

/// Section "Machine Types".
fn machine(id: u16) -> String {
    let name = match id {
        0x14c => "Intel i386",
        0x166 => "MIPS R4000",
        0x1a2 => "Hitachi SH3",
        0x1c0 => "ARMv4",
        0x1c2 => "ARMv4T",
        0x1c4 => "ARMv7",
        0x1f0 => "PowerPC 32-bit (little-endian)",
        0x200 => "Intel Itanium",
        0x266 => "MIPS16",
        0xebc => "EFI byte code",
        0x5032 => "RISC-V 32-bit",
        0x5064 => "RISC-V 64-bit",
        0x6232 => "LoongArch 32-bit",
        0x6264 => "LoongArch 64-bit",
        0x8664 => "x86-64",
        0x9041 => "Mitsubishi M32R",
        0xa641 => "ARM64 (x86-64 ABI)",
        0xaa64 => "ARM64",
        _ => return format!("Unknown processor {id:#06x}"),
    };
    name.to_owned()
}

/// "MS-DOS Stub" puts the signature's offset at 3c. "COFF File Header",
/// "Optional Header", and "Windows Subsystem" give the fields after it.
pub fn image(input: &Input) -> Option<Match> {
    const MIME: &str = "application/vnd.microsoft.portable-executable";
    let head = input.head;
    // A text can start with these letters too, but not with the numbers that follow.
    if !head.starts_with(b"MZ") || !head.get(..64)?.contains(&0) {
        return None;
    }
    let start = u64::from(le32(head, 0x3c)?);
    let signed = input.slice(start, 4).is_some_and(|s| s == b"PE\0\0");
    let coff = start.checked_add(4).and_then(|at| input.slice(at, 20));
    let Some(coff) = coff.filter(|_| signed) else {
        let old = input
            .slice(start, 64)
            .and_then(|header| segmented(input, &header));
        let linear = || {
            let header = input.slice(start, 20)?;
            let (words, extensions) = linear(&header)?;
            let words = format!("MS-DOS executable, {words}");
            Some(Match::new(words, "application/x-dosexec").extensions(extensions))
        };
        return old.or_else(linear).or_else(|| {
            let answer = Match::new("MS-DOS executable, MZ for MS-DOS", "application/x-dosexec");
            Some(answer.extensions("exe/com/vlm/drv"))
        });
    };
    let (arch, sections) = (le16(&coff, 0)?, le16(&coff, 2)?);
    let (optional_len, flags) = (le16(&coff, 16)?, le16(&coff, 18)?);
    let optional = input
        .slice(start + 24, optional_len.into())
        .unwrap_or_default();
    let (kind, directories) = match le16(&optional, 0) {
        Some(0x10b) => ("PE32", 96),
        Some(0x20b) => ("PE32+", 112),
        // Images are required to have it ("Optional Header (Image Only)").
        _ => return Some(Match::new("PE unknown optional header", MIME)),
    };
    let library = flags & 0x2000 != 0;
    // The build tools of Wine write their mark behind the MS-DOS header.
    let wine = match head.get(0x40..) {
        Some(rest) if rest.starts_with(b"Wine builtin DLL") => Some("WINE"),
        Some(rest) if rest.starts_with(b"Wine placeholder DLL") => Some("WINE stub"),
        _ => None,
    };
    let windows = |system: &str, use_: &str| {
        let version = |at| le16(&optional, at).unwrap_or(0);
        let use_ = if library && use_ != "native" {
            "DLL"
        } else {
            use_
        };
        match wine.filter(|_| system.starts_with("MS")) {
            Some(wine) => format!("{wine} ({use_})"),
            None => format!("{system} {}.{:02} ({use_})", version(48), version(50)),
        }
    };
    let subsystem = le16(&optional, 68).unwrap_or(0);
    let (target, extensions) = match subsystem {
        1 => (windows("MS Windows", "native"), "exe/sys"),
        2 => (windows("MS Windows", "GUI"), "exe/scr"),
        3 => (windows("MS Windows", "console"), "exe/com"),
        7 => (windows("POSIX", "EXE"), "exe"),
        9 => (windows("MS Windows CE", "EXE"), "exe"),
        10 => ("EFI (application)".into(), "efi"),
        11 => ("EFI (boot service driver)".into(), "efi"),
        12 => ("EFI (runtime driver)".into(), "efi"),
        13 => ("EFI (ROM)".into(), "efi"),
        14 => ("XBOX".into(), ""),
        16 => (windows("MS Windows", "boot application"), "efi/exe"),
        0 => ("Unknown subsystem 0".into(), ""),
        _ => (format!("Unknown subsystem {subsystem:#x}"), ""),
    };
    let mut text = format!("{kind} executable for {target}, {}", machine(arch));
    // "Characteristics", and the CLR header in "Optional Header Data Directories".
    if flags & 0x0200 != 0 {
        text.push_str(" (stripped to external PDB)");
    }
    if flags & 0x1000 != 0 {
        text.push_str(" system file");
    }
    if le32(&optional, directories + 14 * 8).is_some_and(|at| at != 0) {
        text.push_str(" Mono/.Net assembly");
    }
    if sections > 1 {
        text.push_str(&format!(", {sections} sections"));
    }
    let extensions = match subsystem {
        10..=13 => extensions,
        _ if !library => extensions,
        1 => "dll/sys",
        2 | 3 => "dll/cpl/tlb/ocx/acm/ax/ime",
        _ => "dll",
    };
    Some(Match::new(text, MIME).extensions(extensions))
}

/// Microsoft, "Executable-File Header Format" (KB 65122): the versions of the linker and of
/// Windows, the flags, the number of segments, the system, and the table of names that are
/// not kept in memory, whose first one says what a library is.
fn segmented(input: &Input, header: &[u8]) -> Option<Match> {
    if !header.starts_with(b"NE") {
        return None;
    }
    let mut text = format!("MS-DOS executable, NE version {}", header[2]);
    if header[2] >= 6 {
        text += &format!(".{:02}", header[3]);
    }
    text += " for ";
    match header[0x36] {
        1 => text += "OS/2 1.x",
        5 | 6 => text += "MS-DOS",
        0 | 2 => {
            text += "MS Windows ";
            match (header[0x3f], header[0x3e]) {
                _ if header[2] < 5 => text += "1.x/2.x (real mode only)",
                (0, _) => text += "1.x/2.x (real mode only)",
                (3, 0) => text += "3.00 (real+protected mode)",
                (major, minor) => text += &format!("{major}.{minor:02}"),
            }
        }
        other => text += &format!("unknown OS {other:#x}"),
    }
    let flags = le16(header, 12)?;
    let name = || input.slice(u64::from(le32(header, 0x2c)?) + 1, 7);
    let extensions = if flags & 0x8000 != 0 {
        let (words, extensions) = match le16(header, 0x1c)? {
            _ if name().is_some_and(|name| name == b"FONTRES") => (" (DLL, font)", "fon/fot"),
            0 => (" (DLL, resource-only)", "dll"),
            _ => (" (DLL)", "dll/drv/3gr/cpl/vbx"),
        };
        text += words;
        extensions
    } else {
        text += " (EXE)";
        text += match flags & 0x700 {
            0x100 => " (full screen)",
            0x200 => " (console)",
            0x300 => " (GUI)",
            _ => "",
        };
        "exe/scr"
    };
    Some(Match::new(text, "application/x-ms-ne-executable").extensions(extensions))
}

/// A linear executable without a program for MS-DOS before it.
pub fn bare(head: &[u8]) -> Option<Match> {
    if !head.starts_with(b"LX\0\0\0\0\0\0") {
        return None;
    }
    let (words, extensions) = linear(head)?;
    let words = words.replacen("LX", "LX executable", 1);
    Some(Match::new(words, "application/x-lx-executable").extensions(extensions))
}

/// IBM, "LX - Linear eXecutable Module Format Description", "32-bit Linear EXE Header". The
/// older LE, which the drivers of Windows 95 have too, starts in the same way.
fn linear(header: &[u8]) -> Option<(String, &'static str)> {
    let name = match header.get(..2)? {
        b"LX" => "LX",
        b"LE" => "LE",
        _ => return None,
    };
    let (cpu, system, flags) = (le16(header, 8)?, le16(header, 10)?, le32(header, 16)?);
    let mut text = format!("{name} for ");
    text += &match system {
        1 => "OS/2".to_owned(),
        2 => "MS Windows".to_owned(),
        3 => "MS-DOS 4.x".to_owned(),
        4 => "MS Windows (VxD)".to_owned(),
        _ => format!("unknown OS {}", hex(system)),
    };
    let (kind, extensions) = match flags & 0x38000 {
        _ if system == 4 => ("", "vxd/pdr/mpd"),
        0 => (" (EXE)", "exe"),
        0x8000 => (" (DLL)", "dll"),
        0x18000 => (" (PMDLL)", "dll"),
        0x20000 => (" (PDD)", "sys"),
        0x28000 => (" (VDD)", "sys"),
        _ => (" (unknown kind)", ""),
    };
    text += kind;
    text += match flags & 0x38700 {
        0x100 => " (full screen)",
        0x200 => " (console)",
        0x300 => " (GUI)",
        _ => "",
    };
    text += match cpu {
        1 => ", Intel i286",
        2 => ", Intel i386",
        3 => ", Intel i486",
        4 => ", Intel i586",
        _ => ", unknown CPU",
    };
    Some((text, extensions))
}

/// A COM program has no header. These start with an instruction of the 8086 that such a program
/// often begins with: a move to AX, or a short jump ahead in the file.
pub fn command(head: &[u8]) -> Option<Match> {
    let &[first, second, third, fourth, ref rest @ ..] = head else {
        return None;
    };
    let starts = match first {
        0xb8 => true,
        0xeb => second < 0x80 && head.len() > 30.max(usize::from(second) + 2),
        _ => false,
    };
    let word = |b: [u8; 4]| format!("{:08x}", u32::from_be_bytes(b));
    let mut text = format!(
        "DOS executable (COM), start instruction 0x{}",
        word([first, second, third, fourth])
    );
    if let Some(more) = rest.first_chunk() {
        text = text + " " + &word(*more);
    }
    starts.then(|| Match::new(text, "application/x-dosexec").extensions("com"))
}

/// An object starts with the COFF header and has no optional one. It lacks a
/// signature, so the section table ("Section Table (Section Headers)") has to fit too.
pub fn object(input: &Input) -> Option<Match> {
    let head = input.head;
    let arch = le16(head, 0)?;
    if !matches!(arch, 0x14c | 0x8664 | 0xaa64) || le16(head, 16)? != 0 {
        return None;
    }
    let (sections, created) = (le16(head, 2)?, le32(head, 4)?);
    let (symbols_at, symbols) = (le32(head, 8)?, le32(head, 12)?);
    let table = input.slice(20, 40 * usize::from(sections))?;
    let names: Vec<_> = table
        .chunks_exact(40)
        .map(|row| {
            let end = row[..8].iter().position(|&b| b == 0).unwrap_or(8);
            &row[..end]
        })
        .collect();
    let readable = |name: &&[u8]| !name.is_empty() && name.iter().all(u8::is_ascii_graphic);
    if names.is_empty() || !names.iter().all(readable) {
        return None;
    }
    let mut text = format!("{} COFF object file", machine(arch));
    if symbols != 0 {
        text.push_str(", not stripped");
    }
    text.push_str(&format!(", {sections} section"));
    if sections != 1 {
        text.push('s');
    }
    if symbols != 0 {
        text.push_str(&format!(
            ", symbol offset={symbols_at:#x}, {symbols} symbols"
        ));
    }
    if created != 0 {
        text.push_str(&format!(", created {}", date(created)));
    }
    for (place, name) in ["1st", "2nd"].iter().zip(names) {
        let name = std::str::from_utf8(name).ok()?;
        text.push_str(&format!(", {place} section name \"{name}\""));
    }
    Some(Match::new(text, "application/x-coff").extensions("o/obj/lib"))
}
