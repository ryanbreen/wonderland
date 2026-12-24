//! The details of -v. PCI Local Bus 3.0 sections 6.1 to 6.3 (64-byte header,
//! command, status, BARs, and capability list). Offsets are in bytes.
use crate::{
    names::Names,
    read::{Ending, Function},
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

/// The flags, addresses, windows, and capabilities. `registers` keeps to what
/// the function's own registers say (-b).
pub fn show(out: &mut dyn Write, f: &Function, names: &Names, registers: bool) -> io::Result<()> {
    let header = f.header();
    if header > 2 {
        return writeln!(out, "\t!!! Unknown header type {header:02x}");
    }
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
    let speed = ["fast", "medium", "slow", "??"][usize::from((status >> 9) & 3)];
    write!(out, "{speed} devsel")?;
    if command & 4 != 0 {
        write!(out, ", latency {}", f.raw[13])?;
    }
    let line = u32::from(f.raw[60]);
    let interrupt = f.system.interrupt.filter(|_| !registers).unwrap_or(line);
    if interrupt != 0 {
        write!(out, ", IRQ {interrupt}")?;
    }
    if let Some(node) = &f.system.numa {
        write!(out, ", NUMA node {node}")?;
    }
    if let Some(group) = &f.system.group {
        write!(out, ", IOMMU group {group}")?;
    }
    writeln!(out)?;
    let resources = f.system.resources.as_deref().filter(|_| !registers);
    let count = [6, 2, 1][usize::from(header)];
    match resources {
        Some(rows) => {
            for &[start, end, flags] in rows.iter().take(count) {
                if start | end | flags != 0 {
                    let size = (end >= start && end != 0).then(|| u128::from(end - start) + 1);
                    region(out, command, start, flags as u32 & 15, size)?;
                }
            }
        }
        None => registers_regions(out, f, count)?,
    }
    match header {
        0 => rom(out, f, 48, resources)?,
        1 => {
            bridge(out, &f.raw)?;
            rom(out, f, 56, resources)?;
        }
        _ => cardbus(out, f)?,
    }
    capabilities(out, f, names)
}

fn registers_regions(out: &mut dyn Write, f: &Function, count: usize) -> io::Result<()> {
    let mut i = 0;
    while i < count {
        let low = f.long(16 + 4 * i);
        i += 1;
        if matches!(low, 0 | 0xffff_ffff) {
            continue;
        }
        if low & 1 != 0 {
            region(out, f.word(4), u64::from(low & !3), 1, None)?;
            continue;
        }
        let mut base = u64::from(low & !15);
        if low & 6 == 4 && i < count {
            base |= u64::from(f.long(16 + 4 * i)) << 32;
            i += 1;
        }
        region(out, f.word(4), base, low & 15, None)?;
    }
    Ok(())
}

fn region(
    out: &mut dyn Write,
    command: u16,
    base: u64,
    kind: u32,
    bytes: Option<u128>,
) -> io::Result<()> {
    let port = kind & 1 != 0;
    if port {
        write!(out, "\tI/O ports at {base:04x}")?;
    } else {
        let width = ["32-bit", "low-1M", "64-bit", "type 3"][(kind >> 1 & 3) as usize];
        let prefix = if kind & 8 != 0 { "" } else { "non-" };
        match base {
            0 => write!(out, "\tMemory at <unassigned>")?,
            _ => write!(out, "\tMemory at {base:08x}")?,
        }
        write!(out, " ({width}, {prefix}prefetchable)")?;
    }
    if command & (if port { 1 } else { 2 }) == 0 {
        write!(out, " [disabled]")?;
    }
    if let Some(bytes) = bytes {
        write!(out, " {}", size(bytes))?;
    }
    writeln!(out)
}

/// The expansion ROM. The system may know of one that its register has lost.
fn rom(
    out: &mut dyn Write,
    f: &Function,
    at: usize,
    resources: Option<&[[u64; 3]]>,
) -> io::Result<()> {
    let register = f.long(at);
    let own = u64::from(register & !0x7ff);
    let own = if register == 0xffff_ffff { 0 } else { own };
    let row = resources
        .and_then(|rows| rows.get(6))
        .filter(|row| row[0] != 0);
    let base = row.map_or(own, |row| row[0]);
    if base == 0 {
        return Ok(());
    }
    write!(out, "\tExpansion ROM at {base:08x}")?;
    if own == 0 {
        write!(out, " [virtual]")?;
    }
    if register & 1 == 0 || own == 0 {
        write!(out, " [disabled]")?;
    } else if f.word(4) & 2 == 0 {
        write!(out, " [disabled by cmd]")?;
    }
    if let Some([start, end, _]) = row.filter(|row| row[1] >= row[0]) {
        write!(out, " {}", size(u128::from(end - start) + 1))?;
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
// registers. Window limits include the last granule.
fn bridge(out: &mut dyn Write, d: &[u8]) -> io::Result<()> {
    buses(out, d)?;
    let long = |i| u64::from(word(d, i)) | u64::from(word(d, i + 2)) << 16;
    let mut window = |name: &str, base: u64, limit: u64, bits: usize| -> io::Result<()> {
        if base > limit {
            return writeln!(out, "\t{name} behind bridge: [disabled] [{bits}-bit]");
        }
        let width = bits / 4;
        let size = size(u128::from(limit) - u128::from(base) + 1);
        writeln!(
            out,
            "\t{name} behind bridge: {base:0width$x}-{limit:0width$x} {size} [{bits}-bit]"
        )
    };
    let wide = d[28] & 1 != 0;
    let port = |i: usize| {
        (u64::from(d[28 + i] & 0xf0) << 8)
            | if wide {
                u64::from(word(d, 48 + 2 * i)) << 16
            } else {
                0
            }
    };
    window("I/O", port(0), port(1) | 0xfff, if wide { 32 } else { 16 })?;
    for (name, at) in [("Memory", 32), ("Prefetchable memory", 36)] {
        let wide = at == 36 && d[at] & 1 != 0;
        let mem = |i: usize| {
            (u64::from(word(d, at + 2 * i) & 0xfff0) << 16)
                | if wide { long(40 + 4 * i) << 32 } else { 0 }
        };
        window(name, mem(0), mem(1) | 0xfffff, if wide { 64 } else { 32 })?;
    }
    Ok(())
}

// PC Card Standard 8, Volume 7 (PCI-to-CardBus bridges), header type 2.
fn cardbus(out: &mut dyn Write, f: &Function) -> io::Result<()> {
    buses(out, &f.raw)?;
    let command = f.word(4);
    let control = f.word(62);
    let state = |base, limit, bit| {
        if base > limit || command & bit == 0 {
            " [disabled]"
        } else {
            ""
        }
    };
    for i in 0..2 {
        let (base, limit) = (f.long(28 + 8 * i), f.long(32 + 8 * i) | 0xfff);
        let prefetch = if control & (0x100 << i) != 0 {
            " (prefetchable)"
        } else {
            ""
        };
        let state = state(base, limit, 2);
        writeln!(
            out,
            "\tMemory window {i}: {base:08x}-{limit:08x}{state}{prefetch}"
        )?;
    }
    for i in 0..2 {
        let (base, limit) = (f.long(44 + 8 * i) & !3, f.long(48 + 8 * i) | 3);
        let state = state(base, limit, 1);
        writeln!(out, "\tI/O window {i}: {base:08x}-{limit:08x}{state}")?;
    }
    if f.known < 128 {
        return writeln!(out, "\t<access denied to the rest>");
    }
    match f.word(68) & !1 {
        0 => Ok(()),
        _ => writeln!(out, "\t16-bit legacy interface ports at {:04x}", f.word(68)),
    }
}

fn capabilities(out: &mut dyn Write, f: &Function, names: &Names) -> io::Result<()> {
    let (found, ending) = f.capabilities();
    let mut express = false;
    for at in found {
        write!(out, "\tCapabilities: [{at:02x}] ")?;
        writeln!(out, "{}", capability(f, at, names))?;
        express |= f.raw[at] == 0x10;
    }
    match ending {
        Ending::Whole => {}
        Ending::Denied => writeln!(out, "\tCapabilities: <access denied>")?,
        Ending::Looped(at) => writeln!(out, "\tCapabilities: [{at:02x}] <chain looped>")?,
        Ending::Broken(at) => writeln!(out, "\tCapabilities: [{at:02x}] <chain broken>")?,
    }
    if express {
        extended(out, f)?;
    }
    Ok(())
}

// Capability IDs from the PCI-SIG code and ID assignment table. PCI PM 1.2
// section 3.2, PCI Local Bus 3.0 section 6.8 (MSI and MSI-X), PCI Express Base
// 3.0 section 7.8, HyperTransport 3.1 section 7, and VIRTIO 1.2 section 4.1.4.
fn capability(f: &Function, at: usize, names: &Names) -> String {
    let control = f.word(at + 2);
    let sign = |bit: u16| on(control & bit != 0);
    let (low, high) = (f.raw[at + 2], f.raw[at + 3]);
    match f.raw[at] {
        0 => "Null".into(),
        1 => format!("Power Management version {}", control & 7),
        2 => format!("AGP version {}.{}", low >> 4, low & 15),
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
        9 if f.word(0) == 0x1af4 && low >= 16 => format!(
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
            let number = (control >> 4) & 15;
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
                _ => return format!("Express Unknown type {number}, IntMsgNum {}", control >> 9),
            };
            let slot = match number {
                4 | 6 | 8 => format!(" (Slot{})", sign(0x100)),
                _ => String::new(),
            };
            format!("Express {kind}{slot}, IntMsgNum {}", control >> 9)
        }
        0x11 => format!(
            "MSI-X: Enable{} Count={} Masked{}",
            sign(0x8000),
            (control & 0x7ff) + 1,
            sign(0x4000)
        ),
        0x12 => format!("SATA HBA v{}.{}", low >> 4, low & 15),
        0x13 => "PCI Advanced Features".into(),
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
            return format!("Revision ID: {:x}.{:02x}", control >> 5 & 7, control & 31);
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
fn extended(out: &mut dyn Write, f: &Function) -> io::Result<()> {
    let mut seen = [false; 1024];
    let mut at = 256;
    while at + 12 <= f.known.min(4096) {
        let header = f.long(at);
        if matches!(header, 0 | 0xffff_ffff) {
            return Ok(());
        }
        write!(out, "\tCapabilities: [{at:03x}] ")?;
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
                    "Vendor Specific Information: ID={:04x} Rev={:x} Len={:03x} <?>",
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
