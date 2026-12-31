//! The build attributes of the 32-bit Arm processors, which .ARM.attributes holds:
//! "Addenda to, and Errata in, the ABI for the Arm Architecture", "Build Attributes".
use crate::{string, Elf};

pub const SECTION: u32 = 0x7000_0003;

/// One attribute of the whole file.
#[derive(Debug, PartialEq)]
pub struct Attribute<'a> {
    pub tag: u64,
    pub number: u64,
    pub text: &'a [u8],
}

fn leb(data: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = data.split_first()?;
        *data = rest;
        n |= u64::from(b & 127) << shift;
        if b < 128 {
            return Some(n);
        }
    }
    None
}
/// Whether the value of a tag is a string. The numbers of the later tags tell.
fn texts(tag: u64) -> bool {
    matches!(tag, 4 | 5 | 65 | 67) || tag > 32 && tag & 1 == 1
}

/// The attributes that the vendor "aeabi" defines, from the parts for the whole file.
pub fn read<'a>(e: &Elf<'a>) -> Vec<Attribute<'a>> {
    let section = e.sections.iter().find(|s| s.kind == SECTION);
    let mut out = Vec::new();
    if let Some(data) = section.and_then(|s| s.data.strip_prefix(b"A")) {
        // What is damaged ends the list, and what came before it stands.
        let _ = vendors(e, data, &mut out);
    }
    out
}
fn vendors<'a>(e: &Elf<'a>, mut data: &'a [u8], out: &mut Vec<Attribute<'a>>) -> Option<()> {
    while !data.is_empty() {
        let size = e.layout.word(data.get(..4)?, 0) as usize;
        let vendor = data.get(4..size)?;
        data = &data[size..];
        let name = string(vendor, 0).ok()?;
        if name != b"aeabi" {
            continue;
        }
        let mut parts = &vendor[name.len() + 1..];
        while !parts.is_empty() {
            let size = e.layout.word(parts.get(1..5)?, 0) as usize;
            let mut part = parts.get(5..size)?;
            let scope = parts[0];
            parts = &parts[size..];
            // Tag_File. The parts for single sections and symbols say less.
            while scope == 1 && !part.is_empty() {
                let tag = leb(&mut part)?;
                let number = if texts(tag) { 0 } else { leb(&mut part)? };
                let mut text = &[][..];
                if texts(tag) || tag == 32 {
                    text = string(part, 0).ok()?;
                    part = &part[text.len() + 1..];
                }
                out.push(Attribute { tag, number, text });
            }
        }
    }
    Some(())
}

const ARCH: &str = "Pre-v4|v4|v4T|v5T|v5TE|v5TEJ|v6|v6KZ|v6T2|v6K|v7|v6-M|v6S-M|v7E-M|v8|v8-R|v8-M.baseline|v8-M.mainline|v8.1-A|v8.2-A|v8.3-A|v8.1-M.mainline|v9";
const ALLOWED: &str = "Not Allowed|Allowed";
const USED: &str = "Unused|Needed";
/// The names of the tags, and of their values from zero.
#[rustfmt::skip]
const TAGS: [(u64, &str, &str); 45] = [
    (4, "CPU_raw_name", ""),
    (5, "CPU_name", ""),
    (6, "CPU_arch", ARCH),
    (7, "CPU_arch_profile", "None"),
    (8, "ARM_ISA_use", "No|Yes"),
    (9, "THUMB_ISA_use", "No|Thumb-1|Thumb-2|Yes"),
    (10, "FP_arch", "No|VFPv1|VFPv2|VFPv3|VFPv3-D16|VFPv4|VFPv4-D16|FP for ARMv8|FPv5/FP-D16 for ARMv8"),
    (11, "WMMX_arch", "No|WMMXv1|WMMXv2"),
    (12, "Advanced_SIMD_arch", "No|NEONv1|NEONv1 with Fused-MAC|NEON for ARMv8|NEON for ARMv8.1"),
    (13, "PCS_config", "None|Bare platform|Linux application|Linux DSO|PalmOS 2004|PalmOS (reserved)|SymbianOS 2004|SymbianOS (reserved)"),
    (14, "ABI_PCS_R9_use", "V6|SB|TLS|Unused"),
    (15, "ABI_PCS_RW_data", "Absolute|PC-relative|SB-relative|None"),
    (16, "ABI_PCS_RO_data", "Absolute|PC-relative|None"),
    (17, "ABI_PCS_GOT_use", "None|direct|GOT-indirect"),
    (18, "ABI_PCS_wchar_t", "None|??? 1|2|??? 3|4"),
    (19, "ABI_FP_rounding", USED),
    (20, "ABI_FP_denormal", "Unused|Needed|Sign only"),
    (21, "ABI_FP_exceptions", USED),
    (22, "ABI_FP_user_exceptions", USED),
    (23, "ABI_FP_number_model", "Unused|Finite|RTABI|IEEE 754"),
    (24, "ABI_align_needed", "None|8-byte|4-byte|??? 3"),
    (25, "ABI_align_preserved", "None|8-byte, except leaf SP|8-byte|??? 3"),
    (26, "ABI_enum_size", "Unused|small|int|forced to int"),
    (27, "ABI_HardFP_use", "As Tag_FP_arch|SP only|Reserved|Deprecated"),
    (28, "ABI_VFP_args", "AAPCS|VFP registers|custom|compatible"),
    (29, "ABI_WMMX_args", "AAPCS|WMMX registers|custom"),
    (30, "ABI_optimization_goals", "None|Prefer Speed|Aggressive Speed|Prefer Size|Aggressive Size|Prefer Debug|Aggressive Debug"),
    (31, "ABI_FP_optimization_goals", "None|Prefer Speed|Aggressive Speed|Prefer Size|Aggressive Size|Prefer Accuracy|Aggressive Accuracy"),
    (32, "compatibility", ""),
    (34, "CPU_unaligned_access", "None|v6"),
    (36, "FP_HP_extension", ALLOWED),
    (38, "ABI_FP_16bit_format", "None|IEEE 754|Alternative Format"),
    (42, "MPextension_use", ALLOWED),
    (44, "DIV_use", "Allowed in Thumb-ISA, v7-R or v7-M|Not allowed|Allowed in v7-A with integer division extension"),
    (46, "DSP_extension", "Follow architecture|Allowed"),
    (48, "MVE_arch", "No MVE|MVE Integer only|MVE Integer and FP"),
    (50, "PAC_extension", "No PAC/AUT instructions|PAC/AUT instructions permitted in the NOP space|PAC/AUT instructions permitted in the NOP and in the non-NOP space"),
    (52, "BTI_extension", "BTI instructions not permitted|BTI instructions permitted in the NOP space|BTI instructions permitted in the NOP and in the non-NOP space"),
    (64, "nodefaults", ""),
    (65, "also_compatible_with", ""),
    (66, "T2EE_use", ALLOWED),
    (67, "conformance", ""),
    (68, "Virtualization_use", "Not Allowed|TrustZone|Virtualization Extensions|TrustZone and Virtualization Extensions"),
    (70, "MPextension_use_legacy", ALLOWED),
    (74, "BTI_use", "Compiled without branch target enforcement|Compiled with branch target enforcement"),
];
const PACRET: &str = "Compiled without return address signing and authentication|Compiled with return address signing and authentication";

impl Attribute<'_> {
    /// The line that readelf writes.
    pub fn line(&self) -> String {
        let text = String::from_utf8_lossy(self.text);
        let n = self.number;
        let known = match self.tag {
            76 => Some((76, "PACRET_use", PACRET)),
            tag => TAGS.into_iter().find(|t| t.0 == tag),
        };
        let Some((tag, name, values)) = known else {
            let tag = self.tag;
            return if texts(tag) {
                format!("Tag_unknown_{tag}: \"{text}\"")
            } else {
                format!("Tag_unknown_{tag}: {n} ({n:#x})")
            };
        };
        let value = match tag {
            7 => match u8::try_from(n) {
                Ok(b'A') => Some("Application".into()),
                Ok(b'R') => Some("Realtime".into()),
                Ok(b'M') => Some("Microcontroller".into()),
                Ok(b'S') => Some("Application or Realtime".into()),
                _ => None,
            },
            24 | 25 if (4..=12).contains(&n) => {
                Some(format!("8-byte and up to {}-byte extended", 1 << n))
            }
            32 => Some(format!("flag = {n}, vendor = {text}")),
            64 => Some("True".into()),
            65 => Some(match self.text {
                [6, n, ..] => ARCH.split('|').nth(usize::from(*n)).unwrap_or("???").into(),
                _ => "???".into(),
            }),
            4 | 5 | 67 => Some(format!("\"{text}\"")),
            _ => None,
        };
        let value = value.or_else(|| {
            let i = usize::try_from(n).ok()?;
            values.split('|').nth(i).map(str::to_owned)
        });
        let value = value.unwrap_or_else(|| format!("??? ({n})"));
        format!("Tag_{name}: {value}")
    }
}

#[test]
fn a_damaged_list_ends_and_never_loops() {
    let mut seed = 7u32;
    let mut data =
        b"\x1f\0\0\0aeabi\0\x01\x15\0\0\0\x05v7\0\x06\x0a\x07A\x20\x01x\0\x41\x06\x0a\0".to_vec();
    let elf = |data: &[u8]| {
        let e = Elf {
            bytes: &[],
            layout: Default::default(),
            kind: 1,
            machine: 40,
            flags: 0,
            entry: 0,
            shoff: 0,
            phoff: 0,
            shstrndx: 0,
            sections: vec![],
            programs: vec![],
            bases: vec![],
        };
        let mut out = Vec::new();
        let whole = vendors(&e, data, &mut out).is_some();
        (whole, out.iter().map(Attribute::line).collect::<Vec<_>>())
    };
    let (whole, lines) = elf(&data);
    assert!(whole, "{lines:?}");
    assert_eq!(lines[1], "Tag_CPU_arch: v7");
    assert_eq!(lines[2], "Tag_CPU_arch_profile: Application");
    for _ in 0..2000 {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let at = (seed >> 8) as usize % data.len();
        data[at] = (seed >> 20) as u8;
        elf(&data);
    }
}
