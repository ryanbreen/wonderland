//! The registers that -vv adds below the capabilities of the older buses, and
//! below Enhanced Allocation. AGP 3.0 section 5, PCI-X Addendum 2.0 chapter 7,
//! HyperTransport 3.1 chapter 7, and PCI Express Base 6.0 section 7.8.5.
use crate::{read::Function, registers::marks};
use std::io::{self, Write};

type Out<'a> = &'a mut dyn Write;

/// The registers of a capability, where a caller has seen that they are there.
struct Registers<'a>(&'a Function, usize);
impl Registers<'_> {
    fn byte(&self, at: usize) -> u32 {
        self.0.raw[self.1 + at].into()
    }
    fn word(&self, at: usize) -> u32 {
        self.0.word(self.1 + at).into()
    }
    fn long(&self, at: usize) -> u32 {
        self.0.long(self.1 + at)
    }
    fn holds(&self, size: usize) -> bool {
        self.1 + size <= self.0.known.min(256)
    }
}

/// AGP: how far apart its two registers are is all that they differ in.
pub fn agp(out: Out, f: &Function, at: usize) -> io::Result<()> {
    let r = Registers(f, at);
    if !r.holds(12) {
        return Ok(());
    }
    let (status, command) = (r.long(4), r.long(8));
    let fast = r.byte(2) >> 4 >= 3 && status & 8 != 0;
    let rate = |value: u32| {
        let names = if fast { ["x4", "x8", "x16"] } else { ["x1", "x2", "x4"] };
        let set = names.iter().enumerate().filter(|(bit, _)| value >> bit & 1 != 0);
        match set.map(|(_, name)| *name).collect::<Vec<_>>().join(",") {
            none if none.is_empty() => "<none>".into(),
            names => names,
        }
    };
    writeln!(
        out,
        "\t\tStatus: RQ={} {} ArqSz={} Cal={} {} Rate={}",
        (status >> 24) + 1,
        marks(status, "Iso:16"),
        status >> 13 & 7,
        status >> 10 & 7,
        marks(status, "SBA:9 ITACoh:8 GART64:7 HTrans:6 64bit:5 FW:4 AGP3:3"),
        rate(status)
    )?;
    writeln!(
        out,
        "\t\tCommand: RQ={} ArqSz={} Cal={} {} Rate={}",
        (command >> 24) + 1,
        command >> 13 & 7,
        command >> 10 & 7,
        marks(command, "SBA:9 AGP:8 GART64:7 64bit:5 FW:4"),
        rate(command)
    )
}

/// The bus, the device, and the function that a register holds.
fn place(value: u32) -> String {
    let (bus, slot, function) = (value >> 8 & 255, value >> 3 & 31, value & 7);
    format!("Dev={bus:02x}:{slot:02x}.{function}")
}

pub fn pci_x(out: Out, f: &Function, at: usize) -> io::Result<()> {
    let r = Registers(f, at);
    if f.header() == 1 {
        if !r.holds(16) {
            return Ok(());
        }
        let (second, status) = (r.word(2), r.long(4));
        let flags = "64bit:0 133MHz SCD USC SCO SRD";
        let clock = match second >> 6 & 7 {
            0 => "conv".into(),
            1 => "66MHz".into(),
            2 => "100MHz".into(),
            3 => "133MHz".into(),
            other => format!("?{other}"),
        };
        writeln!(out, "\t\tSecondary Status: {} Freq={clock}", marks(second, flags))?;
        writeln!(out, "\t\tStatus: {} {}", place(status), marks(status >> 16, flags))?;
        for (name, at) in [("Upstream", 8), ("Downstream", 12)] {
            let (capacity, limit) = (r.word(at), r.word(at + 2));
            writeln!(out, "\t\t{name}: Capacity={capacity} CommitmentLimit={limit}")?;
        }
        return Ok(());
    }
    if !r.holds(8) {
        return Ok(());
    }
    const SPLIT: [u32; 8] = [1, 2, 3, 4, 8, 12, 16, 32];
    let split = |value: u32| SPLIT[(value & 7) as usize];
    let (command, status) = (r.word(2), r.long(4));
    writeln!(
        out,
        "\t\tCommand: {} RBC={} OST={}",
        marks(command, "DPERE:0 ERO"),
        512 << (command >> 2 & 3),
        split(command >> 4)
    )?;
    writeln!(
        out,
        "\t\tStatus: {} {} DC={} DMMRBC={} DMOST={} DMCRS={} {}",
        place(status),
        marks(status, "64bit:16 133MHz SCD USC"),
        if status & 1 << 20 == 0 { "simple" } else { "bridge" },
        512 << (status >> 21 & 3),
        split(status >> 23),
        8 << (status >> 26 & 7),
        marks(status, "RSCEM:29 266MHz 533MHz")
    )
}

pub fn hypertransport(out: Out, f: &Function, at: usize) -> io::Result<()> {
    let r = Registers(f, at);
    let command = r.word(2);
    match command >> 11 {
        0..=3 if r.holds(28) => ends(out, &r, command),
        4..=7 if r.holds(24) => host(out, &r, command),
        // A fixed address is that of every PC, and has no registers.
        21 if command & 2 == 0 && r.holds(12) => {
            let (low, high) = (r.long(4) & 0xfff0_0000, r.long(8));
            writeln!(out, "\t\tMapping Address Base: {high:08x}{low:08x}")
        }
        _ => Ok(()),
    }
}

/// Whether a revision has the registers of 1.02, and a line for one between
/// the drafts, whose registers are not all known.
fn revision(out: Out, revision: u32) -> io::Result<bool> {
    if (0x12..0x22).contains(&revision) {
        writeln!(out, "\t\t!!! Possibly incomplete decoding")?;
    }
    Ok(revision >= 0x22)
}

/// The control, the configuration, and, with `more`, what 1.02 added to them.
fn link(out: Out, r: &Registers, name: &str, at: usize, more: bool) -> io::Result<()> {
    let (control, widths) = (r.word(at), r.word(at + 2));
    let flags = "CFlE:1 CST CFE <LkFail Init EOC TXO";
    write!(out, "\t\tLink Control{name}: {}", marks(control, flags))?;
    write!(out, " <CRCErr={:x}", control >> 8 & 15)?;
    if more {
        write!(out, " {}", marks(control, "IsocEn:12 LSEn ExtCTL 64b"))?;
    }
    write!(out, "\n\t\tLink Config{name}:")?;
    let parts = [
        ("MLWI", "DwFcIn"),
        ("MLWO", "DwFcOut"),
        ("LWI", "DwFcInEn"),
        ("LWO", "DwFcOutEn"),
    ];
    for (i, (name, flow)) in parts.into_iter().enumerate() {
        let value = widths >> (4 * i);
        match value & 7 {
            bits @ (2 | 6) => write!(out, " {name}=[{bits}]")?,
            7 => write!(out, " {name}=N/C")?,
            bits => write!(out, " {name}={}bit", [8, 16, 0, 32, 2, 4][bits as usize])?,
        }
        if more {
            write!(out, " {}{}", flow, if value & 8 == 0 { '-' } else { '+' })?;
        }
    }
    writeln!(out)
}

const CLOCKS: &str = "200MHz:0 300MHz 400MHz 500MHz 600MHz 800MHz 1.0GHz 1.2GHz 1.4GHz 1.6GHz Vend:15";

/// The clock of a link, its errors, and the clocks that it can have.
fn clock(out: Out, r: &Registers, name: &str, at: usize) -> io::Result<()> {
    let value = r.byte(at);
    let clocks = CLOCKS.split([' ', ':']).filter(|name| name.parse::<u32>().is_err());
    let clock = match value & 15 {
        15 => "Vend".into(),
        n @ 10.. => format!("[{n:x}]"),
        n => clocks.into_iter().nth(n as usize).unwrap_or_default().to_owned(),
    };
    writeln!(out, "\t\tLink Frequency{name}: {clock}")?;
    writeln!(out, "\t\tLink Error{name}: {}", marks(value, "<Prot:4 <Ovfl <EOC CTLTm"))?;
    let able = marks(r.word(at + 1), CLOCKS);
    writeln!(out, "\t\tLink Frequency Capability{name}: {able}")
}

fn errors(out: Out, r: &Registers, at: usize) -> io::Result<()> {
    let names = "PFlE:0 OFlE PFE OFE EOCFE RFE CRCFE SERRFE CF RE PNFE ONFE EOCNFE RNFE CRCNFE SERRNFE";
    writeln!(out, "\t\tError Handling: {}", marks(r.word(at), names))?;
    writeln!(
        out,
        "\t\tPrefetchable memory behind bridge Upper: {:02x}-{:02x}",
        r.byte(at + 2),
        r.byte(at + 3)
    )
}

/// A device in a chain, which has a link to each side.
fn ends(out: Out, r: &Registers, command: u32) -> io::Result<()> {
    let number = r.byte(12);
    let more = revision(out, number)?;
    writeln!(
        out,
        "\t\tCommand: BaseUnitID={} UnitCnt={} {}",
        command & 31,
        command >> 5 & 31,
        marks(command, if more { "MastHost:10 DefDir DUL" } else { "MastHost:10 DefDir" })
    )?;
    link(out, r, " 0", 4, more)?;
    link(out, r, " 1", 8, more)?;
    writeln!(out, "\t\tRevision ID: {}.{:02}", number >> 5, number & 31)?;
    if !more {
        return Ok(());
    }
    clock(out, r, " 0", 13)?;
    let names = "IsocFC:0 LDTSTOP CRCTM ECTLT 64bA UIDRD";
    writeln!(out, "\t\tFeature Capability: {}", marks(r.byte(16), names))?;
    clock(out, r, " 1", 17)?;
    errors(out, r, 22)?;
    writeln!(out, "\t\tBus Number: {:02x}", r.byte(26))
}

/// The end of a chain, which has one link.
fn host(out: Out, r: &Registers, command: u32) -> io::Result<()> {
    let number = r.byte(8);
    let more = revision(out, number)?;
    write!(out, "\t\tCommand: {}", marks(command, "WarmRst:0 DblEnd"))?;
    if more {
        write!(
            out,
            " DevNum={} {}",
            command >> 2 & 31,
            marks(command, "ChainSide:7 HostHide Slave:10 <EOCErr DUL")
        )?;
    }
    writeln!(out)?;
    link(out, r, "", 4, more)?;
    writeln!(out, "\t\tRevision ID: {}.{:02}", number >> 5, number & 31)?;
    if !more {
        return Ok(());
    }
    clock(out, r, "", 9)?;
    let features = r.word(12);
    let names = "IsocFC:0 LDTSTOP CRCTM ECTLT 64bA UIDRD ExtRS:8 UCnfE";
    writeln!(out, "\t\tFeature Capability: {}", marks(features, names))?;
    // Only an extended register set has the rest.
    match features & 1 << 8 {
        0 => Ok(()),
        _ => errors(out, r, 18),
    }
}

/// What the resource of an entry is for.
fn property(value: u32) -> String {
    match value {
        0 => "memory space, non-prefetchable",
        1 => "memory space, prefetchable",
        2 => "I/O space",
        3 => "VF memory space, prefetchable",
        4 => "VF memory space, non-prefetchable",
        5 => "allocation behind bridge, non-prefetchable memory",
        6 => "allocation behind bridge, prefetchable memory",
        7 => "allocation behind bridge, I/O space",
        0xfd => "memory space resource unavailable for use",
        0xfe => "I/O space resource unavailable for use",
        0xff => "entry unavailable for use",
        _ => return format!("[{value:02x}]"),
    }
    .into()
}

pub fn allocation(out: Out, f: &Function, at: usize) -> io::Result<()> {
    let r = Registers(f, at);
    let count = r.byte(2) & 63;
    let mut at = if f.header() == 1 { 8 } else { 4 };
    for number in 0..count {
        if !r.holds(at + 4) {
            return Ok(());
        }
        let entry = r.long(at);
        let size = entry & 7;
        let end = at + 4 + 4 * size as usize;
        writeln!(
            out,
            "\t\tEntry {number}: {} EntrySize={size}",
            marks(entry, "Enable:31 Writable:30")
        )?;
        let target = match entry >> 4 & 15 {
            bar @ 0..=5 => format!("BAR {bar}"),
            6 => "resource behind function".into(),
            7 => "not indicated".into(),
            8 => "expansion ROM".into(),
            bar @ 9..=14 => format!("VF-BAR {}", bar - 9),
            _ => "reserved".into(),
        };
        writeln!(out, "\t\t\t BAR Equivalent Indicator: {target}")?;
        let (first, second) = (entry >> 8 & 255, entry >> 16 & 255);
        writeln!(out, "\t\t\t PrimaryProperties: {}", property(first))?;
        let other = if second == 0xff { ", PrimaryProperties should be used" } else { "" };
        writeln!(out, "\t\t\t SecondaryProperties: {}{other}", property(second))?;
        if size >= 2 && r.holds(end) {
            // Bit 1 of each says that its upper half follows the two of them.
            let (base, most) = (r.long(at + 4), r.long(at + 8));
            let mut next = at + 12;
            let mut upper = |low: u32| {
                if low & 2 == 0 || next + 4 > end {
                    return String::new();
                }
                next += 4;
                format!("{:x}", r.long(next - 4))
            };
            writeln!(out, "\t\t\t Base: {}{:08x}", upper(base), base & !3)?;
            writeln!(out, "\t\t\t MaxOffset: {}{:08x}", upper(most), most | 3)?;
        }
        at = end;
    }
    Ok(())
}
