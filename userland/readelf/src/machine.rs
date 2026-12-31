//! The names of processors, systems, and flags that the file header holds.
use bu_elf::Elf;
use std::borrow::Cow;

pub(super) const ARM: u16 = 40;

/// The processors by e_machine (System V gABI, "Machine Information").
#[rustfmt::skip]
const MACHINES: [(u16, &str); 38] = [
    (0, "None"),
    (1, "WE32100"),
    (2, "Sparc"),
    (3, "Intel 80386"),
    (4, "MC68000"),
    (5, "MC88000"),
    (6, "Intel MCU"),
    (7, "Intel 80860"),
    (8, "MIPS R3000"),
    (10, "MIPS R4000 big-endian"),
    (15, "HPPA"),
    (18, "Sparc v8+"),
    (20, "PowerPC"),
    (21, "PowerPC64"),
    (22, "IBM S/390"),
    (ARM, "ARM"),
    (42, "Renesas / SuperH SH"),
    (43, "Sparc v9"),
    (50, "Intel IA-64"),
    (62, "Advanced Micro Devices X86-64"),
    (83, "Atmel AVR 8-bit microcontroller"),
    (88, "Renesas M32R (formerly Mitsubishi M32r)"),
    (92, "OpenRISC 1000"),
    (93, "ARCompact"),
    (94, "Tensilica Xtensa Processor"),
    (106, "Analog Devices Blackfin"),
    (164, "QUALCOMM DSP6 Processor"),
    (180, "Intel L1OM"),
    (181, "Intel K1OM"),
    (183, "AArch64"),
    (189, "Xilinx MicroBlaze"),
    (190, "NVIDIA CUDA architecture"),
    (195, "ARCv2"),
    (224, "AMD GPU"),
    (243, "RISC-V"),
    (247, "Linux BPF"),
    (252, "C-SKY"),
    (258, "LoongArch"),
];
/// The processor that a file is for.
pub(super) fn name(e: &Elf) -> Cow<'static, str> {
    match MACHINES.iter().find(|m| m.0 == e.machine) {
        Some(m) => m.1.into(),
        None => format!("<unknown>: {:#x}", e.machine).into(),
    }
}

/// The system whose rules a file follows.
pub(super) fn system(e: &Elf) -> Cow<'static, str> {
    let name = match (e.machine, e.bytes[7]) {
        (_, 0) => "UNIX - System V",
        (_, 1) => "UNIX - HP-UX",
        (_, 2) => "UNIX - NetBSD",
        (_, 3) => "UNIX - GNU",
        (_, 6) => "UNIX - Solaris",
        (_, 7) => "UNIX - AIX",
        (_, 8) => "UNIX - IRIX",
        (_, 9) => "UNIX - FreeBSD",
        (_, 10) => "UNIX - TRU64",
        (_, 11) => "Novell - Modesto",
        (_, 12) => "UNIX - OpenBSD",
        (_, 13) => "VMS - OpenVMS",
        (_, 14) => "HP - Non-Stop Kernel",
        (_, 15) => "AROS",
        (_, 16) => "FenixOS",
        (_, 17) => "Nuxi CloudABI",
        (_, 18) => "Stratus Technologies OpenVOS",
        (ARM, 65) => "ARM FDPIC",
        (ARM, 97) => "ARM",
        (_, n) => return format!("<unknown: {n:x}>").into(),
    };
    name.into()
}

/// The flags word, and what it says on 32-bit Arm ("ELF for the Arm Architecture",
/// "ELF header", and the older GNU meanings of the files without a version).
pub(super) fn flags(e: &Elf) -> String {
    let mut text = format!("{:#x}", e.flags);
    if e.machine != ARM || e.flags == 0 {
        return text;
    }
    let mut rest = e.flags & 0x00ff_ffff;
    for (bit, name) in [
        (1, "relocatable executable"),
        (0x20, "position independent"),
    ] {
        if rest & bit != 0 {
            text += ", ";
            text += name;
            rest &= !bit;
        }
    }
    let (version, bits): (_, &[(u32, &str)]) = match e.flags >> 24 {
        0 => (
            "GNU EABI",
            &[
                (4, "interworking enabled"),
                (8, "uses APCS/26"),
                (0x10, "uses APCS/float"),
                (0x40, "8 bit structure alignment"),
                (0x80, "uses new ABI"),
                (0x100, "uses old ABI"),
                (0x200, "software FP"),
                (0x400, "VFP"),
            ],
        ),
        1 => ("Version1 EABI", &[(4, "sorted symbol tables")]),
        2 => (
            "Version2 EABI",
            &[
                (4, "sorted symbol tables"),
                (8, "dynamic symbols use segment index"),
                (0x10, "mapping symbols precede others"),
            ],
        ),
        3 => return text + ", Version3 EABI",
        4 => ("Version4 EABI", &[(0x80_0000, "BE8")]),
        5 => (
            "Version5 EABI",
            &[
                (0x200, "soft-float ABI"),
                (0x400, "hard-float ABI"),
                (0x80_0000, "BE8"),
            ],
        ),
        _ => ("<unrecognized EABI>", &[]),
    };
    text += ", ";
    text += version;
    for (bit, name) in bits {
        if rest & bit != 0 {
            text += ", ";
            text += name;
            rest &= !bit;
        }
    }
    if rest != 0 {
        text += ", <unknown>";
    }
    text
}
