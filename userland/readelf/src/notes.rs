//! Note sections and segments.
use super::*;

/// The name of a property whose word holds one feature in each bit, and their names
/// ("ELF for the Arm 64-bit Architecture", and the x86-64 psABI, "Program Property").
fn features(machine: u16, kind: u32) -> Option<(&'static str, &'static str)> {
    const LEVELS: &str = "x86-64-baseline x86-64-v2 x86-64-v3 x86-64-v4";
    const OLD: &str = "i486 586 686 SSE SSE2 SSE3 SSSE3 SSE4_1 SSE4_2 AVX AVX2 AVX512F AVX512CD AVX512ER AVX512PF AVX512VL AVX512DQ AVX512BW";
    const SETS: &str = "CMOV SSE SSE2 SSE3 SSSE3 SSE4_1 SSE4_2 AVX AVX2 FMA AVX512F AVX512CD AVX512ER AVX512PF AVX512VL AVX512DQ AVX512BW AVX512_4FMAPS AVX512_4VNNIW AVX512_BITALG AVX512_IFMA AVX512_VBMI AVX512_VBMI2 AVX512_VNNI AVX512_BF16";
    const STATE: &str = "x86 x87 MMX XMM YMM ZMM FXSR XSAVE XSAVEOPT XSAVEC TMM MASK";
    Some(match (machine, kind) {
        (_, 0xb0008000) => ("1_needed", "indirect_external_access"),
        (183, 0xc0000000) => ("AArch64 feature", "BTI PAC GCS"),
        (3 | 6 | 62, _) => match kind {
            0xc0000000 => ("x86 ISA used", OLD),
            0xc0000001 => ("x86 ISA needed", OLD),
            0xc0000002 => ("x86 feature", "IBT SHSTK LAM_U48 LAM_U57"),
            0xc0008000 => ("x86 ISA needed", SETS),
            0xc0008001 => ("x86 feature needed", STATE),
            0xc0008002 => ("x86 ISA needed", LEVELS),
            0xc0010000 => ("x86 ISA used", SETS),
            0xc0010001 => ("x86 feature used", STATE),
            0xc0010002 => ("x86 ISA used", LEVELS),
            _ => return None,
        },
        _ => return None,
    })
}

// GNU_PROPERTY_AARCH64_FEATURE_1_AND has a 32-bit payload. ELF64 pads each
// property to eight bytes, and ELF32 to four, independently of the note header.
fn properties(e: &Elf, mut desc: &[u8], w: &mut dyn Write, wide: bool) -> Result {
    let l = e.layout;
    write!(
        w,
        "NT_GNU_PROPERTY_TYPE_0{}      Properties: ",
        if wide { '\t' } else { '\n' }
    )?;
    if desc.len() < 8 || !desc.len().is_multiple_of(4) {
        let size = desc.len();
        return writeln!(w, "<corrupt GNU_PROPERTY_TYPE, size = {size:#x}>");
    }
    while !desc.is_empty() {
        let Some((header, rest)) = desc.split_first_chunk::<8>() else {
            return Err(bad("short property header"));
        };
        let kind = l.word(header, 0);
        let size = l.word(header, 4) as usize;
        let (data, next) = rest
            .split_at_checked(size.next_multiple_of(l.address_size()))
            .ok_or_else(|| bad("short property data"))?;
        match kind {
            1 if size == l.address_size() => write!(w, "stack size: {:#x}", l.address(data, 0))?,
            2 if size == 0 => write!(w, "no copy on protected")?,
            3 if size == 0 => write!(w, "memory seal")?,
            0xb0000000..=0xb0007fff if size == 4 => {
                write!(w, "UINT32_AND ({kind:#x}): {:#x}", l.word(data, 0))?
            }
            1 => write!(w, "stack size: <corrupt length: {size:#x}>")?,
            _ if features(e.machine, kind).is_some() => {
                let (label, names) = features(e.machine, kind).unwrap();
                write!(w, "{label}: ")?;
                if size != 4 {
                    write!(w, "<corrupt length: {size:#x}>")?;
                } else {
                    let bits = l.word(data, 0);
                    let names: Vec<_> = names.split(' ').collect();
                    let set = (0..32).filter(|i| bits >> i & 1 != 0);
                    let set: Vec<String> = set
                        .map(|i| match names.get(i) {
                            Some(name) => {
                                name.replace('_', if kind >> 28 == 11 { " " } else { "_" })
                            }
                            None => format!("<unknown: {:x}>", 1u32 << i),
                        })
                        .collect();
                    let levels = matches!(
                        kind,
                        0xb0008000 | 0xc0000000 | 0xc0000001 | 0xc0008002 | 0xc0010002
                    );
                    if set.is_empty() && (!levels || e.machine == 183 && kind == 0xc0000000) {
                        write!(w, "<None>")?;
                    }
                    write!(w, "{}", set.join(", "))?;
                }
            }
            _ => {
                let category = match kind {
                    0xc0000000..=0xdfffffff => "processor-specific",
                    0xe0000000.. => "application-specific",
                    _ => "unknown",
                };
                write!(w, "<{category} type {kind:#x} data: ")?;
                for byte in &data[..size] {
                    write!(w, "{byte:02x} ")?;
                }
                write!(w, ">")?;
            }
        }
        desc = next;
        if !desc.is_empty() {
            write!(w, "{}", if wide { ", " } else { "\n\t" })?;
        }
    }
    writeln!(w)
}

#[test]
fn linked_properties() {
    let mut desc = Vec::new();
    for (kind, size, value) in [
        (1u32, 8u32, 0x100000u64),
        (3, 0, 0),
        (0xb0008000, 4, 1),
        (0xc0000000, 8, 1),
        (0xc0000002, 4, 1),
    ] {
        desc.extend(kind.to_le_bytes());
        desc.extend(size.to_le_bytes());
        if size != 0 {
            desc.extend(value.to_le_bytes());
        }
    }
    let mut file = vec![0; 64];
    file[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    let l = bu_elf::Layout::default();
    l.put_half(&mut file, 18, 183);
    l.put_word(&mut file, 20, 1);
    l.put_half(&mut file, 52, 64);
    let e = Elf::parse(&file).unwrap();
    let mut out = Vec::new();
    properties(&e, &desc, &mut out, true).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        concat!(
            "NT_GNU_PROPERTY_TYPE_0\t      Properties: stack size: 0x100000, memory seal, ",
            "1_needed: indirect external access, AArch64 feature: <corrupt length: 0x8>, ",
            "<processor-specific type 0xc0000002 data: 01 00 00 00 >\n"
        )
    );
}

pub(super) fn report(v: &View, w: &mut dyn Write) -> Result {
    if !v.e.sections.is_empty() {
        for s in v.e.sections.iter().filter(|s| s.kind == 7) {
            section(v, s, w)?
        }
        return Ok(());
    }
    for p in v.e.programs.iter().filter(|p| p.kind == 4) {
        writeln!(
            w,
            "\nDisplaying notes found at file offset {:#010x} with length {:#010x}:",
            p.offset, p.filesz
        )?;
        rows(v, p.data, w)?
    }
    Ok(())
}

pub(super) fn section(v: &View, s: &Section, w: &mut dyn Write) -> Result {
    match &v.linked {
        Some(name) => write!(w, "In linked file '{name}': ")?,
        None => writeln!(w)?,
    }
    write!(w, "Displaying notes found in: ")?;
    w.write_all(s.name)?;
    writeln!(w)?;
    rows(v, s.data, w)
}

fn rows(v: &View, mut data: &[u8], w: &mut dyn Write) -> Result {
    writeln!(w, "  Owner                Data size \tDescription")?;
    while let Some((header, rest)) = data.split_first_chunk::<12>() {
        let word = |i: usize| v.e.layout.word(header, i);
        let (name, size, kind) = (word(0) as usize, word(4) as usize, word(8));
        let short = || bad("short note");
        let owner = rest.get(..name).ok_or_else(short)?;
        let owner = owner.strip_suffix(&[0]).unwrap_or(owner);
        let rest = rest.get(name.next_multiple_of(4)..).ok_or_else(short)?;
        let desc = rest.get(..size).ok_or_else(short)?;
        write!(w, "  ")?;
        field(w, owner, 20)?;
        write!(w, " {size:#010x}\t")?;
        if owner == b"GNU" && kind == 5 {
            properties(v.e, desc, w, v.wide)?;
        } else {
            note(v, owner, kind, desc, w)?;
        }
        data = rest.get(size.next_multiple_of(4)..).unwrap_or_default();
    }
    Ok(())
}

/// The text up to the first zero byte.
fn text(data: &[u8]) -> String {
    let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    data[..end]
        .escape_ascii()
        .to_string()
        .replace("\\\"", "\"")
        .replace("\\'", "'")
}

/// A probe point: three addresses, and three strings.
fn probe(e: &Elf, desc: &[u8]) -> Option<String> {
    let size = e.layout.address_size();
    let digits = e.digits();
    let (places, names) = desc.split_at_checked(3 * size)?;
    let at = |i: usize| {
        format!(
            "{:#0width$x}",
            e.layout.address(places, i * size),
            width = digits + 2
        )
    };
    let names: Vec<_> = names.split(|b| *b == 0).collect();
    let [provider, name, arguments, ..] = names[..] else {
        return None;
    };
    Some(format!(
        "    Provider: {}\n    Name: {}\n    Location: {}, Base: {}, Semaphore: {}\n    Arguments: {}",
        text(provider),
        text(name),
        at(0),
        at(1),
        at(2),
        text(arguments)
    ))
}

fn note(v: &View, owner: &[u8], kind: u32, desc: &[u8], w: &mut dyn Write) -> Result {
    let title = match (owner, kind) {
        (b"GNU", 1) => "NT_GNU_ABI_TAG (ABI version tag)",
        (b"GNU", 2) => "NT_GNU_HWCAP (DSO-supplied software HWCAP info)",
        (b"GNU", 3) => "NT_GNU_BUILD_ID (unique build ID bitstring)",
        (b"GNU", 4) => "NT_GNU_GOLD_VERSION (gold version)",
        (b"Go", 4) => "GO BUILDID",
        (b"GNU", 0x100) => "NT_GNU_BUILD_ATTRIBUTE_OPEN",
        (b"GNU", 0x101) => "NT_GNU_BUILD_ATTRIBUTE_FUNC",
        (b"GNU", _) => "",
        (b"FDO", 0xcafe1a7e) => "FDO_PACKAGING_METADATA",
        (b"FDO", 0x407c0c0a) => "FDO_DLOPEN_METADATA",
        (b"stapsdt", 3) => "NT_STAPSDT (SystemTap probe descriptors)",
        (_, 1) => "NT_VERSION (version)",
        (_, 2) => "NT_ARCH (architecture)",
        _ => "",
    };
    if title.is_empty() {
        write!(w, "Unknown note type: ({kind:#010x})")?
    } else {
        write!(w, "{title}")?
    }
    let word = |i: usize| {
        let bytes = desc.get(4 * i..4 * i + 4);
        bytes.map(|b| v.e.layout.word(b, 0))
    };
    let hex = |separator| {
        let bytes: Vec<_> = desc.iter().map(|b| format!("{b:02x}{separator}")).collect();
        bytes.concat()
    };
    let details = match (owner, kind, word(0), word(1), word(2), word(3)) {
        (b"GNU", 1, Some(os), Some(major), Some(minor), Some(patch)) => {
            let names = [
                "Linux", "Hurd", "Solaris", "FreeBSD", "NetBSD", "Syllable", "NaCl",
            ];
            let os = names.get(os as usize).unwrap_or(&"Unknown");
            format!("    OS: {os}, ABI: {major}.{minor}.{patch}")
        }
        (b"GNU", 2, Some(count), Some(mask), ..) => {
            format!("      Hardware Capabilities: num entries: {count}, enabled mask: {mask:x}")
        }
        (b"GNU", 3, ..) => format!("    Build ID: {}", hex("")),
        (b"GNU", 4, ..) => format!("    Version: {}", desc.escape_ascii()),
        (b"FDO", 0xcafe1a7e, ..) => format!("    Packaging Metadata: {}", text(desc)),
        (b"FDO", 0x407c0c0a, ..) => format!("    Dlopen Metadata: {}", text(desc)),
        (b"stapsdt", 3, ..) => probe(v.e, desc).unwrap_or_default(),
        _ if desc.is_empty() => String::new(),
        (b"GNU", ..) => format!("    Description data: {}", hex(" ")),
        _ => format!("   description data: {}", hex(" ")),
    };
    match (v.wide, details.is_empty()) {
        (true, _) => writeln!(w, "\t{details}"),
        (_, true) => writeln!(w),
        _ => writeln!(w, "\n{details}"),
    }
}
