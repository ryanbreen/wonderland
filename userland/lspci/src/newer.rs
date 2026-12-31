//! The registers that -vv adds below the newer extended capabilities. PCI
//! Express Base 6.0 sections 7.9.8 (links of the root complex), 7.9.10 (event
//! collectors), 7.9.11 (multicast), 7.8.6 and 7.9.24 (resizable regions),
//! 7.7.10 (lane margins), 7.9.24 (data objects), and 7.9.26 (encryption).
use crate::{read::Function, registers::marks};
use std::io::{self, Write};

type Out<'a> = &'a mut dyn Write;

/// The registers of a capability. One that was not read ends the lines below it.
struct Registers<'a>(&'a Function, usize);
impl Registers<'_> {
    fn long(&self, at: usize) -> Option<u32> {
        let at = self.1 + at;
        (at + 4 <= self.0.known.min(4096)).then(|| self.0.long(at))
    }
    /// Two registers, of which the lower comes first.
    fn wide(&self, at: usize) -> Option<u64> {
        Some(u64::from(self.long(at)?) | u64::from(self.long(at + 4)?) << 32)
    }
}

/// How many bytes of a capability its decoder can want, where that is not little.
pub fn length(id: u32) -> usize {
    match id {
        // Each has a list, of up to 255 links or 256 streams.
        5 | 0x30 => 4096,
        // No other decoder looks at more than a virtual channel's 112 bytes.
        _ => 112,
    }
}

/// The lines of the capability at `at`, of a function that is the `port` of a
/// root complex or a switch, or not. `places` puts the place of a register before its line.
pub fn show(out: Out, f: &Function, at: usize, port: bool, places: bool) -> io::Result<()> {
    let r = Registers(f, at);
    let mut lines = Vec::new();
    match f.word(at) {
        5 => _ = links(&mut lines, &r),
        7 => _ = collector(&mut lines, &r, f.raw[at + 2] & 15),
        0x12 => _ = multicast(&mut lines, &r, port),
        0x15 | 0x24 => _ = resizable(&mut lines, &r),
        0x27 => _ = margins(&mut lines, &r),
        0x2e => _ = objects(&mut lines, &r),
        0x30 => _ = encryption(&mut lines, &r, places),
        _ => {}
    }
    for line in lines {
        writeln!(out, "\t\t{line}")?;
    }
    Ok(())
}

fn links(lines: &mut Vec<String>, r: &Registers) -> Option<()> {
    let own = r.long(4)?;
    let kind = match own & 255 {
        0 => "Config".into(),
        1 => "Egress".into(),
        2 => "Internal".into(),
        other => format!("??{other}"),
    };
    let (port, component) = (own >> 24, own >> 16 & 255);
    lines.push(format!(
        "Desc:\tPortNumber={port:02x} ComponentID={component:02x} EltType={kind}"
    ));
    for number in 0..own >> 8 & 255 {
        let at = 16 + 16 * number as usize;
        let (Some(about), Some(address)) = (r.long(at), r.wide(at + 8)) else {
            lines.push(format!("Link{number}:\t<unreadable>"));
            return None;
        };
        let config = about & 2 != 0;
        lines.push(format!(
            "Link{number}:\tDesc:\tTargetPort={:02x} TargetComponent={:02x} {} LinkType={} {}",
            about >> 24,
            about >> 16 & 255,
            marks(about, "AssocRCRB:2"),
            if config { "Config" } else { "MemMapped" },
            marks(about, "LinkValid:0")
        ));
        if !config {
            lines.push(format!("\tAddr:\t{address:016x}"));
            continue;
        }
        // The low three bits say how many bits the number of the bus has, and 0 is 8.
        let bits = match address & 7 {
            0 => 8,
            bits => bits,
        };
        let (bus, slot, function) = (
            address >> 20 & ((1 << bits) - 1),
            address >> 15 & 31,
            address >> 12 & 7,
        );
        lines.push(format!(
            "\tAddr:\t{bus:02x}:{slot:02x}.{function}  CfgSpace={address:016x}"
        ));
    }
    Some(())
}

fn collector(lines: &mut Vec<String>, r: &Registers, version: u8) -> Option<()> {
    let map = r.long(4)?;
    let mut ranges = Vec::new();
    let mut slot = 0;
    while slot < 32 {
        let first = slot;
        while slot < 32 && map >> slot & 1 != 0 {
            slot += 1;
        }
        match slot - first {
            0 => slot += 1,
            1 => ranges.push(first.to_string()),
            _ => ranges.push(format!("{first}-{}", slot - 1)),
        }
    }
    lines.push(match ranges.is_empty() {
        true => "RCiEPBitmap: [none]".into(),
        false => format!("RCiEPBitmap: RCiEP at Device(s): {}", ranges.join(", ")),
    });
    if version >= 2 {
        let buses = r.long(8)?;
        let (first, last) = (buses >> 8 & 255, buses >> 16 & 255);
        lines.push(format!("AssociatedBusNumbers: {first:02x}-{last:02x}"));
    }
    Some(())
}

fn multicast(lines: &mut Vec<String>, r: &Registers, port: bool) -> Option<()> {
    let (have, base) = (r.long(4)?, r.wide(8)?);
    let size = |bits: u32| match 1u64.checked_shl(bits) {
        Some(bytes) => format!("{bits} ({bytes} bytes)"),
        None => bits.to_string(),
    };
    let most = (have & 63) + 1;
    let set = format!(
        "McastCtl: NumGroups {}, {}",
        (have >> 16 & 63) + 1,
        marks(have, "Enable:31")
    );
    if port {
        lines.push(format!("McastCap: MaxGroups {most}, {}", marks(have, "ECRCRegen:15")));
        lines.push(set);
    } else {
        let window = size(have >> 8 & 63);
        lines.push(format!("McastCap: MaxGroups {most}, WindowSz {window}\t\t{set}"));
    }
    let (index, base) = (base & 63, base & !0xfff);
    lines.push(format!("McastBAR: IndexPos {index}, BaseAddr {base:016x}"));
    for (name, at) in [
        ("McastReceiveVec:     ", 16),
        ("McastBlockAllVec:    ", 24),
        ("McastBlockUntransVec:", 32),
    ] {
        lines.push(format!("{name} {:016x}", r.wide(at)?));
    }
    if port {
        let over = r.wide(40)?;
        let size = match over as u32 & 63 {
            bits @ 0..=5 => format!("{bits} (disabled)"),
            bits => size(bits),
        };
        lines.push(format!("McastOverlayBAR: OverlaySize {size}, BaseAddr {:016x}", over & !63));
    }
    Some(())
}

fn resizable(lines: &mut Vec<String>, r: &Registers) -> Option<()> {
    /// The size that is 2 to this power times 1 MB.
    fn size(power: u32) -> String {
        let unit = ["MB", "GB", "TB", "PB", "EB"].get(power as usize / 10);
        match unit.filter(|_| power < 44) {
            Some(unit) => format!("{}{unit}", 1 << (power % 10)),
            None => "<unknown>".into(),
        }
    }
    let count = r.long(8)? >> 5 & 7;
    if !(1..=6).contains(&count) {
        lines.push(format!(
            "<error in resizable BAR: num_bars={count} is out of specification>"
        ));
        return None;
    }
    for at in (4..).step_by(8).take(count as usize) {
        let (have, set) = (r.long(at)?, r.long(at + 4)?);
        let sizes = u64::from(have >> 4) | u64::from(set >> 16) << 28;
        let mut line = format!("BAR {}: current size: {}", set & 7, size(set >> 8 & 63));
        if sizes != 0 {
            line += ", supported:";
            for power in (0..44).filter(|power| sizes >> power & 1 != 0) {
                line += " ";
                line += &size(power);
            }
        }
        lines.push(line);
    }
    Some(())
}

fn margins(lines: &mut Vec<String>, r: &Registers) -> Option<()> {
    let port = r.long(4)?;
    lines.push(format!("PortCap: Uses {}", marks(port, "Driver:0")));
    lines.push(format!("PortSta: {}", marks(port, "MargReady:16 MargSoftReady")));
    Some(())
}

fn objects(lines: &mut Vec<String>, r: &Registers) -> Option<()> {
    let have = r.long(4)?;
    lines.push(format!("DOECap: {}", marks(have, "IntSup:0")));
    if have & 1 != 0 {
        lines.push(format!("\tIntMsgNum {}", have >> 1 & 0x7ff));
    }
    lines.push(format!("DOECtl: {}", marks(r.long(8)?, "IntEn:1")));
    let names = "Busy:0 IntSta Error ObjectReady:31";
    lines.push(format!("DOESta: {}", marks(r.long(12)?, names)));
    Some(())
}

fn encryption(lines: &mut Vec<String>, r: &Registers, places: bool) -> Option<()> {
    let cipher = |value: u32| match value & 31 {
        0 => "AES-GCM-256-96b",
        _ => "reserved",
    };
    let have = r.long(4)?;
    let count = |bit: u32, count: u32| if have >> bit & 1 != 0 { count + 1 } else { 0 };
    let (links, streams) = (count(0, have >> 13 & 7), count(1, have >> 16 & 255));
    lines.push(format!(
        "IDECap: Lnk={links} Sel={streams} {} Alg='{}' TCs={} {}",
        marks(have, "FlowThru:2 PartHdr Aggr PCPC IDE_KM"),
        cipher(have >> 8),
        (have >> 13 & 7) + 1,
        marks(have, "TeeLim:24")
    ));
    lines.push(format!("IDECtl: {}", marks(r.long(8)?, "FTEn:2")));
    let place = |at: usize| match places {
        true => format!("[{:x}]", r.1 + at),
        false => String::new(),
    };
    // How many requests of a kind may be sealed together.
    let together = |name: &str, value: u32| match value & 3 {
        0 => format!("{name}-"),
        power => format!("{name}={}", 1 << power),
    };
    let control = |value: u32, more: &str| {
        let hidden = match value >> 10 & 15 {
            0 => "no".to_owned(),
            n @ 1..=4 => format!("{}:2", 9 + 8 * n),
            other => format!("??{other}"),
        };
        format!(
            "{} {} {} {} {} HdrEnc={hidden} Alg='{}' TC{}",
            marks(value, "En:0"),
            together("NPR", value >> 2),
            together("PR", value >> 4),
            together("CPL", value >> 6),
            marks(value, more),
            cipher(value >> 14),
            value >> 19 & 7
        )
    };
    let state = |value: u32| match value & 15 {
        0 => "insecure".to_owned(),
        1 => "reserved".to_owned(),
        2 => "secure".to_owned(),
        other => format!("??{other}"),
    };
    let mut at = 12;
    for number in 0..links {
        let (set, status) = (r.long(at)?, r.long(at + 4)?);
        let (control, id) = (control(set, "PCRC:8"), set >> 24);
        let (first, second) = (place(at), place(at + 4));
        lines.push(format!("{first}LinkIDE#{number} Ctl: {control} ID{id}"));
        let (state, failed) = (state(status), marks(status, "RecvChkFail:31"));
        lines.push(format!("{second}LinkIDE#{number} Sta: Status={state} {failed}"));
        at += 8;
    }
    for number in 0..streams {
        let name = format!("SelectiveIDE#{number}");
        let ranges = r.long(at)? & 15;
        lines.push(format!("{}{name} Cap: RID#={ranges}", place(at)));
        let (set, status) = (r.long(at + 4)?, r.long(at + 8)?);
        let other = if set & 1 << 22 == 0 { "" } else { " Default" };
        let (control, id) = (control(set, "PCRC:8 CFG"), set >> 24);
        lines.push(format!("{}{name} Ctl: {control} ID{id}{other}", place(at + 4)));
        let (state, failed) = (state(status), marks(status, "RecvChkFail:31"));
        lines.push(format!("{}{name} Sta: {state} {failed}", place(at + 8)));
        let (last, first) = (r.long(at + 12)?, r.long(at + 16)?);
        lines.push(format!(
            "{}{name} RID: {} Base={:x} Limit={:x} SegBase={:x}",
            place(at + 12),
            marks(first, "Valid:0"),
            first >> 8 & 0xffff,
            last >> 8 & 0xffff,
            first >> 24
        ));
        at += 20;
        for range in 0..ranges {
            let (low, last, first) = (r.long(at)?, r.long(at + 4)?, r.long(at + 8)?);
            let base = u64::from(first) << 32 | u64::from(low >> 8 & 0xfff) << 20;
            let limit = u64::from(last) << 32 | u64::from(low >> 20) << 20 | 0xf_ffff;
            lines.push(format!(
                "{}{name} RID#{range}: {} Base={base:x} Limit={limit:x}",
                place(at),
                marks(low, "Valid:0")
            ));
            at += 12;
        }
    }
    Some(())
}
