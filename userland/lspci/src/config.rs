//! The details of -v. PCI Local Bus 3.0 sections 6.1 to 6.3 (64-byte header,
//! command, status, BARs, and capability list). Offsets are in bytes.
use crate::{
    names::Names,
    read::{Ending, Function},
    registers::{self, marks},
    vpd,
};
use std::io::{self, Write};

fn on(set: bool) -> char {
    if set {
        '+'
    } else {
        '-'
    }
}

fn size(bytes: u128) -> String {
    let mut size = bytes;
    let mut suffix = "";
    for unit in ["K", "M", "G", "T"] {
        if size == 0 || size % 1024 != 0 {
            break;
        }
        suffix = unit;
        size /= 1024;
    }
    format!("[size={size}{suffix}]")
}

/// What to show of a function's registers.
pub struct Shown {
    /// Only what the registers themselves say (-b).
    pub registers: bool,
    /// How often -v was given.
    pub verbose: usize,
}

/// The flags, addresses, windows, and capabilities.
pub fn show(out: &mut dyn Write, f: &Function, names: &Names, shown: &Shown) -> io::Result<()> {
    let header = f.header();
    if header > 2 {
        return writeln!(out, "\t!!! Unknown header type {header:02x}");
    }
    let class = f.word(10);
    if (header == 0 && class == 0x0604) || (header > 0 && class >> 8 != 6) {
        writeln!(
            out,
            "\t!!! Invalid class {class:04x} for header type {header:02x}"
        )?;
    }
    let interrupt = f.system.interrupt.filter(|_| !shown.registers);
    let interrupt = interrupt.unwrap_or(f.raw[60].into());
    if shown.verbose > 1 {
        long_flags(out, f, interrupt)?;
    } else {
        flags(out, f, interrupt)?;
    }
    match f.raw[15] {
        0xc0.. => writeln!(out, "\tBIST is running")?,
        test @ 0x80.. => writeln!(out, "\tBIST result: {:02x}", test & 15)?,
        _ => {}
    }
    let resources = f.system.resources.as_deref();
    let resources = resources.filter(|_| !shown.registers);
    let count = [6, 2, 1][usize::from(header)];
    regions(out, f, count, resources, shown)?;
    match header {
        0 => rom(out, f, 48, resources)?,
        1 => {
            bridge(out, f, resources, shown)?;
            rom(out, f, 56, resources)?;
            if shown.verbose > 1 {
                let set = f.word(62).into();
                let names = "Parity:0 SERR NoISA VGA VGA16 MAbort >Reset FastB2B";
                writeln!(out, "\tBridgeCtl: {}", marks(set, names))?;
                let names = "PriDiscTmr:8 SecDiscTmr DiscTmrStat DiscTmrSERREn";
                writeln!(out, "\t\t{}", marks(set, names))?;
            }
        }
        _ => cardbus(out, f, shown)?,
    }
    if header == 2 && f.known < 128 {
        return Ok(());
    }
    capabilities(out, f, names, shown)
}

const SPEEDS: [&str; 4] = ["fast", "medium", "slow", "??"];

fn flags(out: &mut dyn Write, f: &Function, interrupt: u32) -> io::Result<()> {
    let command = f.word(4);
    let status = f.word(6);
    write!(out, "\tFlags: ")?;
    for (set, flag) in [
        (command & 4 != 0, "bus master"),
        (command & 32 != 0, "VGA palette snoop"),
        (command & (1 << 7) != 0, "stepping"),
        (command & (1 << 9) != 0, "fast Back2Back"),
        (status & 32 != 0, "66MHz"),
        (status & 64 != 0, "user-definable features"),
    ] {
        if set {
            write!(out, "{flag}, ")?;
        }
    }
    let speed = SPEEDS[usize::from((status >> 9) & 3)];
    write!(out, "{speed} devsel")?;
    if command & 4 != 0 {
        write!(out, ", latency {}", f.raw[13])?;
    }
    if interrupt != 0 {
        write!(out, ", IRQ {interrupt}")?;
    }
    if let Some(node) = &f.system.numa {
        write!(out, ", NUMA node {node}")?;
    }
    if let Some(group) = &f.system.group {
        write!(out, ", IOMMU group {group}")?;
    }
    writeln!(out)
}

/// A status register: that of a function, or that of the bus behind a bridge.
fn status(value: u16, first: &str, errors: &str) -> String {
    let (value, speed) = (value.into(), SPEEDS[usize::from((value >> 9) & 3)]);
    let first = marks(value, first);
    format!("{first} DEVSEL={speed} {}", marks(value, errors))
}

/// Every bit of the command and status registers, for -vv.
fn long_flags(out: &mut dyn Write, f: &Function, interrupt: u32) -> io::Result<()> {
    let command = f.word(4);
    let names = "I/O:0 Mem BusMaster SpecCycle MemWINV VGASnoop ParErr Stepping SERR FastB2B DisINTx";
    writeln!(out, "\tControl: {}", marks(command.into(), names))?;
    let status = status(
        f.word(6),
        "Cap:4 66MHz UDF FastB2B ParErr",
        ">TAbort:11 <TAbort <MAbort >SERR <PERR INTx:3",
    );
    writeln!(out, "\tStatus: {status}")?;
    if command & 4 != 0 {
        write!(out, "\tLatency: {}", f.raw[13])?;
        let (least, most) = match f.header() {
            0 => (u32::from(f.raw[62]) * 250, u32::from(f.raw[63]) * 250),
            _ => (0, 0),
        };
        match (least, most) {
            (0, 0) => {}
            (least, 0) => write!(out, " ({least}ns min)")?,
            (0, most) => write!(out, " ({most}ns max)")?,
            (least, most) => write!(out, " ({least}ns min, {most}ns max)")?,
        }
        if f.raw[12] != 0 {
            write!(out, ", Cache Line Size: {} bytes", 4 * u32::from(f.raw[12]))?;
        }
        writeln!(out)?;
    }
    let pin = f.raw[61];
    if pin != 0 || interrupt != 0 {
        let pin = [if pin == 0 { b'?' } else { pin.wrapping_add(b'A' - 1) }];
        write!(out, "\tInterrupt: pin ")?;
        vpd::text(out, &pin)?;
        writeln!(out, " routed to IRQ {interrupt}")?;
    }
    if let Some(node) = &f.system.numa {
        writeln!(out, "\tNUMA node: {node}")?;
    }
    if let Some(group) = &f.system.group {
        writeln!(out, "\tIOMMU group: {group}")?;
    }
    Ok(())
}

/// How many bytes a row of the kernel's table spans.
fn span([start, end, _]: [u64; 3]) -> Option<u128> {
    (end > start).then(|| u128::from(end - start) + 1)
}

fn regions(
    out: &mut dyn Write,
    f: &Function,
    count: usize,
    resources: Option<&[[u64; 3]]>,
    shown: &Shown,
) -> io::Result<()> {
    let mut i = 0;
    while i < count {
        let number = i;
        let register = f.long(16 + 4 * i);
        let known = matches!(register, 0 | 0xffff_ffff);
        i += 1;
        let (base, kind, bytes) = match resources {
            Some(rows) => {
                let row = rows.get(number).copied().unwrap_or_default();
                (row[0], row[2] as u32 & 15, span(row))
            }
            None if known => continue,
            None if register & 1 != 0 => (u64::from(register & !3), 1, None),
            None => {
                let mut base = u64::from(register & !15);
                if register & 6 == 4 {
                    // The upper half has no place after the last register.
                    base = match i < count {
                        true => base | u64::from(f.long(16 + 4 * i)) << 32,
                        false => 0,
                    };
                    i += 1;
                }
                (base, register & 15, None)
            }
        };
        if resources.is_some() && base == 0 && bytes.is_none() {
            continue;
        }
        write!(out, "\t")?;
        if shown.verbose > 1 {
            write!(out, "Region {number}: ")?;
        }
        let enabled = |bit: u16| f.word(4) & bit != 0;
        let lost = if resources.is_some() && register != 0 {
            "<ignored>"
        } else {
            "<unassigned>"
        };
        if kind & 1 != 0 {
            match base {
                0 if !enabled(1) => write!(out, "I/O ports at {lost}")?,
                _ => write!(out, "I/O ports at {base:04x}")?,
            }
            if !enabled(1) {
                write!(out, " [disabled]")?;
            }
        } else {
            let width = ["32-bit", "low-1M", "64-bit", "type 3"][(kind >> 1 & 3) as usize];
            let prefix = if kind & 8 != 0 { "" } else { "non-" };
            match base {
                0 => write!(out, "Memory at {lost}")?,
                _ => write!(out, "Memory at {base:08x}")?,
            }
            write!(out, " ({width}, {prefix}prefetchable)")?;
            // The system may know of one that its register has lost.
            if register == 0 && base != 0 {
                write!(out, " [virtual]")?;
            } else if !enabled(2) {
                write!(out, " [disabled]")?;
            }
        }
        if let Some(bytes) = bytes {
            write!(out, " {}", size(bytes))?;
        }
        writeln!(out)?;
    }
    Ok(())
}

/// The expansion ROM. The system may know of one that its register has lost.
fn rom(
    out: &mut dyn Write,
    f: &Function,
    at: usize,
    resources: Option<&[[u64; 3]]>,
) -> io::Result<()> {
    let mut register = f.long(at);
    let own = u64::from(register & !0x7ff);
    let row = resources.map(|rows| rows.get(6).copied().unwrap_or_default());
    let bytes = row.and_then(span);
    let base = match row {
        Some(row) => row[0],
        None if register == 0xffff_ffff => 0,
        None => own,
    };
    if register == 0 && base == 0 && bytes.is_none() {
        return Ok(());
    }
    let lost = own == 0 && base != 0;
    match base {
        0 if own != 0 => write!(out, "\tExpansion ROM at <ignored>")?,
        0 => write!(out, "\tExpansion ROM at <unassigned>")?,
        _ => write!(out, "\tExpansion ROM at {base:08x}")?,
    }
    if lost {
        write!(out, " [virtual]")?;
        register = row.unwrap_or_default()[2] as u32;
    }
    if register & 1 == 0 {
        write!(out, " [disabled]")?;
    } else if !lost && f.word(4) & 2 == 0 {
        write!(out, " [disabled by cmd]")?;
    }
    if let Some(bytes) = bytes {
        write!(out, " {}", size(bytes))?;
    }
    writeln!(out)
}

fn word(d: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([d[i], d[i + 1]])
}

fn buses(out: &mut dyn Write, d: &[u8]) -> io::Result<()> {
    writeln!(
        out,
        "\tBus: primary={:02x}, secondary={:02x}, subordinate={:02x}, sec-latency={}",
        d[24], d[25], d[26], d[27]
    )
}

// PCI-to-PCI Bridge Architecture 1.2 section 3.2, Type 1 bus and window
// registers. Window limits include the last granule. A kernel that lists the
// windows too has them in the four rows after those of the virtual functions.
fn bridge(
    out: &mut dyn Write,
    f: &Function,
    resources: Option<&[[u64; 3]]>,
    shown: &Shown,
) -> io::Result<()> {
    let d = &f.raw;
    buses(out, d)?;
    let rows = resources.and_then(|rows| rows.get(13..17));
    for (row, name, at) in [
        (0, "I/O", 28),
        (1, "Memory", 32),
        (2, "Prefetchable memory", 36),
    ] {
        let (base, limit) = match name {
            "I/O" => (d[at].into(), d[at + 1].into()),
            _ => (word(d, at), word(d, at + 2)),
        };
        let kind = base & 15;
        if kind != limit & 15 || kind > u16::from(name != "Memory") {
            let name = if row == 0 { name.into() } else { name.to_lowercase() };
            writeln!(out, "\t!!! Unknown {name} range types {base:x}/{limit:x}")?;
            continue;
        }
        let wide = kind == 1;
        let (shift, upper, step) = if row == 0 { (8, 48, 2) } else { (16, 40, 4) };
        let whole = |part: u16, i: usize| {
            let high = match (wide, row) {
                (false, _) => 0,
                (_, 0) => u64::from(word(d, upper + step * i)) << 16,
                _ => u64::from(f.long(upper + step * i)) << 32,
            };
            u64::from(part & !15) << shift | high
        };
        let bits = match (row, wide) {
            (0, false) => 16,
            (2, true) => 64,
            _ => 32,
        };
        let row = rows.map(|rows| rows[row]);
        let ends = (whole(base, 0), whole(limit, 1));
        // A bridge without I/O or prefetchable windows leaves them zero.
        if row.is_some_and(|row| span(row).is_none()) && ends == (0, 0) && name != "Memory" {
            continue;
        }
        window(out, name, row, ends, bits, shown.verbose > 2)?;
    }
    if shown.verbose > 1 {
        let status = status(
            f.word(30),
            "66MHz:5 FastB2B:7 ParErr",
            ">TAbort:11 <TAbort <MAbort <SERR <PERR",
        );
        writeln!(out, "\tSecondary status: {status}")?;
    }
    Ok(())
}

/// One window: the row of the kernel's table where there is one, or the
/// registers, whose addresses are shown of a closed window too for `all`.
fn window(
    out: &mut dyn Write,
    name: &str,
    row: Option<[u64; 3]>,
    (base, limit): (u64, u64),
    bits: usize,
    all: bool,
) -> io::Result<()> {
    write!(out, "\t{name} behind bridge: ")?;
    let port = name == "I/O";
    if let Some((row, bytes)) = row.and_then(|row| Some((row, span(row)?))) {
        // The original says 32-bit of each memory window that the kernel lists,
        // also of one above 4 GiB.
        let (bits, width) = if port { (16, 4) } else { (32, 8) };
        let ([base, limit, _], size) = (row, size(bytes));
        return writeln!(out, "{base:0width$x}-{limit:0width$x} {size} [{bits}-bit]");
    }
    let limit = limit | if port { 0xfff } else { 0xfffff };
    if base <= limit || all {
        let width = bits / 4;
        write!(out, "{base:0width$x}-{limit:0width$x} ")?;
    }
    if base > limit || row.is_some() {
        write!(out, "[disabled]")?;
    } else {
        write!(out, "{}", size(u128::from(limit - base) + 1))?;
    }
    writeln!(out, " [{bits}-bit]")
}

// PC Card Standard 8, Volume 7 (PCI-to-CardBus bridges), header type 2.
fn cardbus(out: &mut dyn Write, f: &Function, shown: &Shown) -> io::Result<()> {
    buses(out, &f.raw)?;
    let command = f.word(4);
    let control = f.word(62);
    let closed = |bit| if command & bit == 0 { " [disabled]" } else { "" };
    let all = shown.verbose > 2;
    for i in 0..2 {
        let (base, limit) = (f.long(28 + 8 * i), f.long(32 + 8 * i));
        let limit = limit.wrapping_add(0xfff);
        if base <= limit || all {
            let prefetch = match control & (0x100 << i) {
                0 => "",
                _ => " (prefetchable)",
            };
            let state = closed(2);
            writeln!(
                out,
                "\tMemory window {i}: {base:08x}-{limit:08x}{state}{prefetch}"
            )?;
        }
    }
    for i in 0..2 {
        let (mut base, mut limit) = (f.long(44 + 8 * i), f.long(48 + 8 * i));
        if base & 1 == 0 {
            (base, limit) = (base & 0xffff, limit & 0xffff);
        }
        let (base, limit) = (base & !3, limit | 3);
        if base <= limit || all {
            let state = closed(1);
            writeln!(out, "\tI/O window {i}: {base:08x}-{limit:08x}{state}")?;
        }
    }
    if f.word(22) & 0x4000 != 0 {
        writeln!(out, "\tSecondary status: SERR")?;
    }
    if shown.verbose > 1 {
        let names = "Parity:0 SERR ISA VGA MAbort:5 >Reset 16bInt PostWrite:10";
        writeln!(out, "\tBridgeCtl: {}", marks(control.into(), names))?;
    }
    if f.known < 128 {
        return writeln!(out, "\t<access denied to the rest>");
    }
    match f.word(68) {
        0 => Ok(()),
        ports => writeln!(out, "\t16-bit legacy interface ports at {ports:04x}"),
    }
}

fn capabilities(
    out: &mut dyn Write,
    f: &Function,
    names: &Names,
    shown: &Shown,
) -> io::Result<()> {
    let (found, ending) = f.capabilities();
    let (mut express, mut extends) = (None, false);
    for at in found {
        write!(out, "\tCapabilities: [{at:02x}] ")?;
        writeln!(out, "{}", capability(f, at, names, shown.verbose > 1))?;
        if shown.verbose > 1 {
            registers::capability(out, f, at)?;
        }
        if f.raw[at] == 0x10 {
            express = Some(at);
        }
        extends |= matches!(f.raw[at], 7 | 0x10);
    }
    match ending {
        Ending::Whole => {}
        Ending::Denied => writeln!(out, "\tCapabilities: <access denied>")?,
        Ending::Looped(at) => writeln!(out, "\tCapabilities: [{at:02x}] <chain looped>")?,
        Ending::Broken(at) => writeln!(out, "\tCapabilities: [{at:02x}] <chain broken>")?,
    }
    if extends {
        extended(out, f, express, shown.verbose)?;
    }
    Ok(())
}

// Capability IDs from the PCI-SIG code and ID assignment table. PCI PM 1.2
// section 3.2, PCI Local Bus 3.0 section 6.8 (MSI and MSI-X), PCI Express Base
// 3.0 section 7.8, HyperTransport 3.1 section 7, and VIRTIO 1.2 section 4.1.4.
fn capability(f: &Function, at: usize, names: &Names, long: bool) -> String {
    let control = f.word(at + 2);
    let sign = |bit: u16| on(control & bit != 0);
    let (low, high) = (f.raw[at + 2], f.raw[at + 3]);
    match f.raw[at] {
        0 => "Null".into(),
        1 => format!("Power Management version {}", control & 7),
        2 => format!("AGP version {:x}.{:x}", low >> 4, low & 15),
        3 => "Vital Product Data".into(),
        4 => format!(
            "Slot ID: {} slots, First{}, chassis {high:02x}",
            low & 31,
            sign(32)
        ),
        5 => format!(
            "MSI: Enable{} Count={}/{} Maskable{} 64bit{}",
            sign(1),
            1u16 << ((control >> 4) & 7),
            1u16 << ((control >> 1) & 7),
            sign(256),
            sign(128)
        ),
        6 => "CompactPCI hot-swap <?>".into(),
        7 if f.header() == 1 => "PCI-X bridge device".into(),
        7 => "PCI-X non-bridge device".into(),
        8 => format!("HyperTransport: {}", hypertransport(control)),
        9 if registers::virtio(f, at) => format!(
            "Vendor Specific Information: VirtIO: {}",
            match high {
                1 => "CommonCfg",
                2 => "Notify",
                3 => "ISR",
                4 => "DeviceCfg",
                _ => "<unknown>",
            }
        ),
        9 => format!("Vendor Specific Information: Len={low:02x} <?>"),
        0x0a => format!(
            "Debug port: BAR={} offset={:04x}",
            control >> 13,
            control & 0x1fff
        ),
        0x0b => "CompactPCI central resource control <?>".into(),
        0x0c => "Hot-plug capable".into(),
        0x0d if at + 8 <= f.known => {
            let board = (f.word(at + 4), f.word(at + 6));
            format!("Subsystem: {}", names.whole_board(f.chip(), board))
        }
        0x0e => "AGP3 <?>".into(),
        0x0f => "Secure device <?>".into(),
        0x10 => {
            let (number, message) = (control >> 4 & 15, control >> 9 & 31);
            let version = match long {
                true => format!("(v{}) ", control & 15),
                false => String::new(),
            };
            let kind = match number {
                0 => "Endpoint",
                1 => "Legacy Endpoint",
                4 => "Root Port",
                5 => "Upstream Port",
                6 => "Downstream Port",
                7 => "PCI-Express to PCI/PCI-X Bridge",
                8 => "PCI/PCI-X to PCI-Express Bridge",
                9 => "Root Complex Integrated Endpoint",
                10 => "Root Complex Event Collector",
                _ => {
                    return format!("Express {version}Unknown type {number}, IntMsgNum {message}");
                }
            };
            let slot = match number {
                4 | 6 | 8 => format!(" (Slot{})", sign(0x100)),
                _ => String::new(),
            };
            format!("Express {version}{kind}{slot}, IntMsgNum {message}")
        }
        0x11 => format!(
            "MSI-X: Enable{} Count={} Masked{}",
            sign(0x8000),
            (control & 0x7ff) + 1,
            sign(0x4000)
        ),
        0x12 if long && at + 8 <= f.known => {
            let place = registers::sata(f.long(at + 4));
            format!("SATA HBA v{}.{} {place}", low >> 4, low & 15)
        }
        0x12 => format!("SATA HBA v{}.{}", low >> 4, low & 15),
        0x13 => "PCI Advanced Features".into(),
        0x14 if f.header() == 1 && at + 6 <= f.known => format!(
            "Enhanced Allocation (EA): NumEntries={}, secondary={}, subordinate={}",
            low & 63,
            f.raw[at + 4],
            f.raw[at + 5]
        ),
        0x14 => format!("Enhanced Allocation (EA): NumEntries={}", low & 63),
        id => format!("Capability ID {id:#04x} [{control:04x}]"),
    }
}

fn hypertransport(control: u16) -> String {
    match control >> 11 {
        0..=3 => "Slave or Primary Interface",
        4..=7 => "Host or Secondary Interface",
        8 => "Switch",
        16 => "Interrupt Discovery and Configuration",
        17 => {
            return format!("Revision ID: {}.{:02}", control >> 5 & 7, control & 31);
        }
        18 => "UnitID Clumping",
        19 => "Extended Configuration Space Access",
        20 => "Address Mapping",
        21 => {
            return format!(
                "MSI Mapping Enable{} Fixed{}",
                on(control & 1 != 0),
                on(control & 2 != 0)
            );
        }
        22 => "DirectRoute",
        23 => "VCSet",
        24 => "Retry Mode",
        25 => "X86 (reserved)",
        kind => return format!("#{kind:02x}"),
    }
    .into()
}

// PCI Express Base 5.0 section 7.6.3: a header of an ID, a version, and the
// next offset. The 16-byte headers of section 7.9 carry the maker's own ID.
fn extended(out: &mut dyn Write, f: &Function, express: Option<usize>, verbose: usize) -> io::Result<()> {
    let long = verbose > 1;
    let kind = express.map_or(0, |at| u32::from(f.word(at + 2)) >> 4 & 15);
    let mut seen = [false; 1024];
    let mut at = 256;
    while at + 12 <= f.known.min(4096) {
        let header = f.long(at);
        if matches!(header, 0 | 0xffff_ffff) {
            return Ok(());
        }
        write!(out, "\tCapabilities: [{at:03x}")?;
        if long {
            write!(out, " v{}", header >> 16 & 15)?;
        }
        write!(out, "] ")?;
        if std::mem::replace(&mut seen[at / 4], true) {
            return writeln!(out, "<chain looped>");
        }
        match header & 0xffff {
            3 => {
                let mut serial = f.raw[at + 4..at + 12].to_vec();
                serial.reverse();
                let serial: Vec<_> = serial.iter().map(|b| format!("{b:02x}")).collect();
                writeln!(out, "Device Serial Number {}", serial.join("-"))?;
            }
            0x0b => {
                let long = f.long(at + 4);
                writeln!(
                    out,
                    "Vendor Specific Information: ID={:04x} Rev={} Len={:03x} <?>",
                    long & 0xffff,
                    long >> 16 & 15,
                    long >> 20
                )?;
            }
            0x23 => {
                let long = f.long(at + 4);
                writeln!(
                    out,
                    "Designated Vendor-Specific: Vendor={:04x} ID={:04x} Rev={} Len={} <?>",
                    long & 0xffff,
                    f.word(at + 8),
                    long >> 16 & 15,
                    long >> 20
                )?;
            }
            id => match extended_name(id) {
                Some(name) => writeln!(out, "{name}")?,
                None => writeln!(out, "Extended Capability ID {id:#x}")?,
            },
        }
        if long {
            registers::extended(out, f, at, kind, verbose > 2)?;
        }
        at = (header >> 20 & 0xffc) as usize;
        if at < 256 {
            return Ok(());
        }
    }
    Ok(())
}

fn extended_name(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "Advanced Error Reporting",
        2 | 9 => "Virtual Channel",
        4 => "Power Budgeting <?>",
        5 => "Root Complex Link",
        6 => "Root Complex Internal Link <?>",
        7 => "Root Complex Event Collector Endpoint Association",
        8 => "Multi-Function Virtual Channel <?>",
        0x0a => "Root Complex Register Block <?>",
        0x0d => "Access Control Services",
        0x0e => "Alternative Routing-ID Interpretation (ARI)",
        0x0f => "Address Translation Service (ATS)",
        0x10 => "Single Root I/O Virtualization (SR-IOV)",
        0x11 => "Multi-Root I/O Virtualization <?>",
        0x12 => "Multicast",
        0x13 => "Page Request Interface (PRI)",
        0x15 => "Physical Resizable BAR",
        0x16 => "Dynamic Power Allocation <?>",
        0x17 => "Transaction Processing Hints",
        0x18 => "Latency Tolerance Reporting",
        0x19 => "Secondary PCI Express",
        0x1a => "Protocol Multiplexing <?>",
        0x1b => "Process Address Space ID (PASID)",
        0x1c => "LN Requester <?>",
        0x1d => "Downstream Port Containment",
        0x1e => "L1 PM Substates",
        0x1f => "Precision Time Measurement",
        0x20 => "PCI Express over M_PHY <?>",
        0x21 => "FRS Queueing <?>",
        0x22 => "Readiness Time Reporting <?>",
        0x24 => "Virtual Resizable BAR",
        0x25 => "Data Link Feature <?>",
        0x26 => "Physical Layer 16.0 GT/s <?>",
        0x27 => "Lane Margining at the Receiver",
        0x28 => "Hierarchy ID <?>",
        0x29 => "Native PCIe Enclosure Management <?>",
        0x2a => "Physical Layer 32.0 GT/s <?>",
        0x2e => "Data Object Exchange",
        0x30 => "Integrity & Data Encryption",
        _ => return None,
    })
}
