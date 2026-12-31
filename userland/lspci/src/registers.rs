//! The registers that -vv adds below each capability. PCI PM 1.2 section 3.2,
//! PCI Local Bus 3.0 section 6.8, PCI Express Base 6.0 chapter 7, and Serial
//! ATA AHCI 1.3.1 section 2.4. Offsets are in bytes from the capability.
use crate::{newer, older, read::Function, vpd};
use std::io::{self, Write};

type Out<'a> = &'a mut dyn Write;

/// Each name with + where its bit is set and - where not. A name carries its
/// bit after a colon, or has the bit after that of the name before it.
pub fn marks(value: u32, names: &str) -> String {
    let mut bit = 0;
    let mut text = String::new();
    for name in names.split(' ') {
        let name = match name.rsplit_once(':') {
            Some((name, at)) => {
                bit = at.parse().unwrap_or(bit);
                name
            }
            None => name,
        };
        if !text.is_empty() {
            text.push(' ');
        }
        text += name;
        text.push(if value >> bit & 1 != 0 { '+' } else { '-' });
        bit += 1;
    }
    text
}

/// The entry of a table, or its last one.
fn pick(table: &[&'static str], index: u32) -> &'static str {
    table[(index as usize).min(table.len() - 1)]
}

fn on(set: bool) -> char {
    if set {
        '+'
    } else {
        '-'
    }
}

/// The lines below a capability of the first 256 bytes, where all of it was read.
pub fn capability(out: Out, f: &Function, at: usize) -> io::Result<()> {
    let holds = |size: usize| at + size <= f.known.min(256);
    let control = f.word(at + 2);
    match f.raw[at] {
        1 if holds(8) => power(out, control, f.word(at + 4), f.raw[at + 6]),
        2 => older::agp(out, f, at),
        3 => {
            let file = f.system.product.as_ref();
            match file.and_then(|file| std::fs::read(file).ok()) {
                Some(data) if !data.is_empty() => vpd::show(out, &data),
                _ => writeln!(out, "\t\tNot readable"),
            }
        }
        5 => {
            let wide = control & 0x80 != 0;
            let data = at + if wide { 12 } else { 8 };
            if data + 2 > f.known.min(256) {
                return Ok(());
            }
            let low = f.long(at + 4);
            let high = if wide { f.long(at + 8) } else { 0 };
            let high = if wide { format!("{high:08x}") } else { String::new() };
            writeln!(out, "\t\tAddress: {high}{low:08x}  Data: {:04x}", f.word(data))?;
            if control & 0x100 != 0 && data + 12 <= f.known.min(256) {
                let (masked, pending) = (f.long(data + 4), f.long(data + 8));
                writeln!(out, "\t\tMasking: {masked:08x}  Pending: {pending:08x}")?;
            }
            Ok(())
        }
        7 => older::pci_x(out, f, at),
        8 => older::hypertransport(out, f, at),
        9 if virtio(f, at) && holds(16) => {
            let (bar, offset, size) = (f.raw[at + 4], f.long(at + 8), f.long(at + 12));
            write!(out, "\t\tBAR={bar} offset={offset:08x} size={size:08x}")?;
            if f.raw[at + 3] == 2 && f.raw[at + 2] >= 20 && holds(20) {
                write!(out, " multiplier={:08x}", f.long(at + 16))?;
            }
            writeln!(out)
        }
        0x10 => express(out, f, at),
        0x11 if holds(12) => {
            for (name, at) in [("Vector table", at + 4), ("PBA", at + 8)] {
                let place = f.long(at);
                writeln!(out, "\t\t{name}: BAR={} offset={:08x}", place & 7, place & !7)?;
            }
            Ok(())
        }
        0x13 if holds(6) => {
            let control = f.long(at + 2);
            writeln!(out, "\t\tAFCap: {}", marks(control, "TP:8 FLR"))?;
            writeln!(out, "\t\tAFCtrl: {}", marks(control, "FLR:16"))?;
            writeln!(out, "\t\tAFStatus: {}", marks(control, "TP:24"))
        }
        0x14 => older::allocation(out, f, at),
        _ => Ok(()),
    }
}

/// Whether a maker's capability is where a virtual device has its registers (VIRTIO 1.2
/// section 4.1.4).
pub fn virtio(f: &Function, at: usize) -> bool {
    let length = usize::from(f.raw[at + 2]);
    f.word(0) == 0x1af4 && length >= 16 && at + length <= 256
}

/// Where a SATA host bus adapter keeps its index and data registers.
pub fn sata(place: u32) -> String {
    let offset = place >> 4 & 0xfffff;
    match place & 15 {
        bar @ 4..=9 => format!("BAR{} Offset={offset:08x}", bar - 4),
        15 => "InCfgSpace".into(),
        bar => format!("BAR??{bar}"),
    }
}

fn power(out: Out, flags: u16, status: u16, bridge: u8) -> io::Result<()> {
    let flags = u32::from(flags);
    let current = [0, 55, 100, 160, 220, 270, 320, 375][(flags >> 6 & 7) as usize];
    writeln!(
        out,
        "\t\tFlags: {} AuxCurrent={current}mA PME({})",
        marks(flags, "PMEClk:3 DSI:5 D1:9 D2"),
        marks(flags, "D0:11 D1 D2 D3hot D3cold").replace(' ', ",")
    )?;
    let status = u32::from(status);
    writeln!(
        out,
        "\t\tStatus: D{} {} DSel={} DScale={} {}",
        status & 3,
        marks(status, "NoSoftRst:3 PME-Enable:8"),
        status >> 9 & 15,
        status >> 13 & 3,
        marks(status, "PME:15")
    )?;
    if bridge != 0 {
        // The bit says B2, and its absence B3.
        let bits = u32::from(bridge) ^ 0x40;
        writeln!(out, "\t\tBridge: {}", marks(bits, "PM:7 B3:6"))?;
    }
    Ok(())
}

const UNITS: [&str; 8] = ["<64ns", "<128ns", "<256ns", "<512ns", "<1us", "<2us", "<4us", "unlimited"];
const LONG_UNITS: [&str; 8] = ["<1us", "<2us", "<4us", "<8us", "<16us", "<32us", "<64us", "unlimited"];
const SPEEDS: [&str; 8] = ["unknown", "2.5GT/s", "5GT/s", "8GT/s", "16GT/s", "32GT/s", "64GT/s", "unknown"];

/// Section 7.5.3.9: a value of 0 to 239 with a scale, or one from the table.
fn watts(value: u32, scale: u32) -> String {
    match value {
        255 if scale == 0 => return ">600W".into(),
        240.. if scale == 0 => return format!("{}W", 250 + 25 * (value - 240)),
        _ => {}
    }
    let whole = 10u32.pow(scale);
    let text = format!("{}.{:03}", value / whole, value % whole * (1000 / whole));
    format!("{}W", text.trim_end_matches('0').trim_end_matches('.'))
}

const ROOT: u32 = 4;
const UPSTREAM: u32 = 5;
const DOWNSTREAM: u32 = 6;
const TO_PCI: u32 = 7;
const FROM_PCI: u32 = 8;
const INTEGRATED: u32 = 9;
const COLLECTOR: u32 = 10;

// Section 7.5.3. What a function has depends on the kind of port it is.
fn express(out: Out, f: &Function, at: usize) -> io::Result<()> {
    let holds = |size: usize| at + size <= f.known.min(256);
    let flags = u32::from(f.word(at + 2));
    let kind = flags >> 4 & 15;
    let endpoint = matches!(kind, 0 | 1);
    let long = |offset| f.long(at + offset);
    let word = |offset| u32::from(f.word(at + offset));
    if !holds(20) {
        return Ok(());
    }
    let have = long(4);
    write!(out, "\t\tDevCap:\tMaxPayload {} bytes, PhantFunc {}", 128 << (have & 7), (1 << (have >> 3 & 3)) - 1)?;
    if endpoint {
        write!(out, ", Latency L0s {}, L1 {}", pick(&UNITS, have >> 6 & 7), pick(&LONG_UNITS, have >> 9 & 7))?;
    }
    write!(out, "\n\t\t\t{}", marks(have, "ExtTag:5"))?;
    let powered = matches!(kind, 0 | 1 | UPSTREAM | TO_PCI);
    if powered {
        write!(out, " {}", marks(have, "AttnBtn:12 AttnInd PwrInd"))?;
    }
    write!(out, " {}", marks(have, "RBE:15"))?;
    if endpoint || kind == INTEGRATED {
        write!(out, " {}", marks(have, "FLReset:28"))?;
    }
    if powered && kind != 1 {
        write!(out, " SlotPowerLimit {}", watts(have >> 18 & 255, have >> 26 & 3))?;
    }
    writeln!(out, " {}", marks(have, "TEE-IO:30"))?;

    let set = word(8);
    writeln!(out, "\t\tDevCtl:\t{}", marks(set, "CorrErr:0 NonFatalErr FatalErr UnsupReq"))?;
    write!(out, "\t\t\t{}", marks(set, "RlxdOrd:4 ExtTag:8 PhantFunc AuxPwr NoSnoop"))?;
    if kind == TO_PCI {
        write!(out, " {}", marks(set, "BrConfRtry:15"))?;
    }
    if (endpoint || kind == INTEGRATED) && have & 1 << 28 != 0 {
        write!(out, " {}", marks(set, "FLReset:15"))?;
    }
    writeln!(out, "\n\t\t\tMaxPayload {} bytes, MaxReadReq {} bytes", 128 << (set >> 5 & 7), 128 << (set >> 12 & 7))?;
    writeln!(out, "\t\tDevSta:\t{}", marks(word(10), "CorrErr:0 NonFatalErr FatalErr UnsupReq AuxPwr TransPend"))?;

    let linked = !matches!(kind, INTEGRATED | COLLECTOR);
    if linked {
        link(out, kind, long(12), word(16), word(18))?;
    }
    if matches!(kind, ROOT | DOWNSTREAM | FROM_PCI) && flags & 0x100 != 0 && holds(28) {
        slot(out, long(20), word(24), word(26))?;
    }
    if matches!(kind, ROOT | COLLECTOR) && holds(36) {
        writeln!(out, "\t\tRootCap: {}", marks(word(30), "CRSVisible:0"))?;
        writeln!(out, "\t\tRootCtl: {}", marks(word(28), "ErrCorrectable:0 ErrNon-Fatal ErrFatal PMEIntEna CRSVisible"))?;
        let state = long(32);
        writeln!(out, "\t\tRootSta: PME ReqID {:04x}, {}", state & 0xffff, marks(state, "PMEStatus:16 PMEPending"))?;
    }
    if flags & 15 < 2 || !holds(if linked { 52 } else { 44 }) {
        return Ok(());
    }
    // Only memory of its own can complete an atomic operation.
    let bars = [6, 2, 1, 0][usize::from(f.header().min(3))];
    let memory = (0..bars).map(|i| f.long(16 + 4 * i));
    let memory = memory.filter(|&bar| !matches!(bar, 0 | 0xffff_ffff));
    let memory = memory.into_iter().any(|bar| bar & 1 == 0);
    second(out, kind, memory, long(36), word(40))?;
    if linked {
        // Of the functions of an endpoint only the first has these.
        let shown = !endpoint || f.slot == 0 && f.function == 0;
        second_link(out, kind, shown, long(44), word(48), word(50))?;
    }
    Ok(())
}

fn link(out: Out, kind: u32, have: u32, set: u32, state: u32) -> io::Result<()> {
    let (speed, width) = (have & 15, have >> 4 & 63);
    write!(out, "\t\tLnkCap:\tPort #{}, Speed {}, Width x{width}, ASPM ", have >> 24, pick(&SPEEDS, speed))?;
    let (short, long) = (pick(&UNITS, have >> 12 & 7), pick(&LONG_UNITS, have >> 15 & 7));
    match have >> 10 & 3 {
        0 => writeln!(out, "not supported")?,
        1 => writeln!(out, "L0s, Exit Latency L0s {short}")?,
        2 => writeln!(out, "L1, Exit Latency L1 {long}")?,
        _ => writeln!(out, "L0s L1, Exit Latency L0s {short}, L1 {long}")?,
    }
    writeln!(out, "\t\t\t{}", marks(have, "ClockPM:18 Surprise LLActRep BwNot ASPMOptComp"))?;
    let power = pick(&["Disabled", "L0s Enabled", "L1 Enabled", "L0s L1 Enabled"], set & 3);
    write!(out, "\t\tLnkCtl:\tASPM {power};")?;
    if matches!(kind, 0 | 1 | ROOT | TO_PCI) {
        write!(out, " RCB {} bytes,", if set & 8 != 0 { 128 } else { 64 })?;
    }
    writeln!(out, " {}", marks(set, "LnkDisable:4 CommClk:6"))?;
    writeln!(out, "\t\t\t{}", marks(set, "ExtSynch:7 ClockPM AutWidDis BWInt AutBWInt"))?;
    let against = |now: u32, most: u32| match now.cmp(&most) {
        std::cmp::Ordering::Greater => " (overdriven)",
        std::cmp::Ordering::Less if !matches!(kind, ROOT | DOWNSTREAM | FROM_PCI) => " (downgraded)",
        _ => "",
    };
    let (now, lanes) = (state & 15, state >> 4 & 63);
    let (slower, narrower) = (against(now, speed), against(lanes, width));
    writeln!(out, "\t\tLnkSta:\tSpeed {}{slower}, Width x{lanes}{narrower}", pick(&SPEEDS, now))?;
    writeln!(out, "\t\t\t{}", marks(state, "TrErr:10 Train SlotClk DLActive BWMgmt ABWMgmt"))
}

fn slot(out: Out, have: u32, set: u32, state: u32) -> io::Result<()> {
    writeln!(out, "\t\tSltCap:\t{}", marks(have, "AttnBtn:0 PwrCtrl MRL AttnInd PwrInd HotPlug:6 Surprise:5"))?;
    let limit = watts(have >> 7 & 255, have >> 15 & 3);
    writeln!(out, "\t\t\tSlot #{}, PowerLimit {limit}; {}", have >> 19, marks(have, "Interlock:17 NoCompl"))?;
    writeln!(out, "\t\tSltCtl:\tEnable: {}", marks(set, "AttnBtn:0 PwrFlt MRL PresDet CmdCplt HPIrq LinkChg:12"))?;
    let light = |at: u32| pick(&["Unknown", "On", "Blink", "Off"], set >> at & 3);
    let bits = marks(set, "Power:10 Interlock");
    writeln!(out, "\t\t\tControl: AttnInd {}, PwrInd {}, {bits}", light(6), light(8))?;
    writeln!(out, "\t\tSltSta:\tStatus: {}", marks(state, "AttnBtn:0 PowerFlt MRL:5 CmdCplt:4 PresDet:6 Interlock"))?;
    writeln!(out, "\t\t\tChanged: {}", marks(state, "MRL:2 PresDet LinkState:8"))
}

/// Device Capabilities 2 and Device Control 2 (sections 7.5.3.15 and 16).
fn second(out: Out, kind: u32, memory: bool, have: u32, set: u32) -> io::Result<()> {
    let range = match have & 15 {
        0 => "Not Supported",
        1 => "Range A",
        2 => "Range B",
        3 => "Range AB",
        6 => "Range BC",
        7 => "Range ABC",
        14 => "Range BCD",
        15 => "Range ABCD",
        _ => "Unknown",
    };
    writeln!(out, "\t\tDevCap2: Completion Timeout: {range}, {}", marks(have, "TimeoutDis:4 NROPrPrP:10 LTR"))?;
    let flush = pick(&["Not Supported", "Via message", "Via WAKE#", "Via message/WAKE#"], have >> 18 & 3);
    write!(out, "\t\t\t {} OBFF {flush}, {}", marks(have, "10BitTagComp:16 10BitTagReq"), marks(have, "ExtFmt:20 EETLPPrefix"))?;
    if have & 1 << 21 != 0 {
        let most = have >> 22 & 3;
        write!(out, ", MaxEETLPPrefixes {}", if most == 0 { 4 } else { most })?;
    }
    let reduce = pick(&["Not Supported", "Dev Specific", "Form Factor Dev Specific", "Reserved"], have >> 24 & 3);
    writeln!(out, "\n\t\t\t EmergencyPowerReduction {reduce}, {}", marks(have, "EmergencyPowerReductionInit:26"))?;
    write!(out, "\t\t\t {}", marks(have, "FRS:31"))?;
    if kind == ROOT {
        let line = pick(&["Not Supported", "64byte cachelines", "128byte cachelines", "Reserved"], have >> 14 & 3);
        write!(out, " LN System CLS {line},")?;
    }
    if matches!(kind, 0 | ROOT) {
        let hints = ["TPHComp- ExtTPHComp-", "TPHComp+ ExtTPHComp-", "", "TPHComp+ ExtTPHComp+"];
        write!(out, " {}", pick(&hints, have >> 12 & 3))?;
    }
    let forwards = matches!(kind, ROOT | DOWNSTREAM);
    if forwards {
        write!(out, " {}", marks(have, "ARIFwd:5"))?;
    }
    writeln!(out)?;
    let routes = matches!(kind, ROOT | UPSTREAM | DOWNSTREAM);
    let names = match (routes, memory || kind == ROOT) {
        (true, true) => "Routing:6 32bit 64bit 128bitCAS",
        (true, false) => "Routing:6",
        (false, true) => "32bit:7 64bit 128bitCAS",
        (false, false) => "",
    };
    if !names.is_empty() {
        writeln!(out, "\t\t\t AtomicOpsCap: {}", marks(have, names))?;
    }
    let time = match set & 15 {
        0 => "50us to 50ms",
        1 => "50us to 100us",
        2 => "1ms to 10ms",
        5 => "16ms to 55ms",
        6 => "65ms to 210ms",
        9 => "260ms to 900ms",
        10 => "1s to 3.5s",
        13 => "4s to 13s",
        14 => "17s to 64s",
        _ => "Unknown",
    };
    let names = if forwards { "TimeoutDis:4 ARIFwd" } else { "TimeoutDis:4" };
    writeln!(out, "\t\tDevCtl2: Completion Timeout: {time}, {}", marks(set, names))?;
    let names = match kind {
        0 | 1 | INTEGRATED => "ReqEn:6",
        ROOT => "ReqEn:6 EgressBlck",
        UPSTREAM | DOWNSTREAM => "EgressBlck:7",
        _ => "",
    };
    if !names.is_empty() {
        writeln!(out, "\t\t\t AtomicOpsCtl: {}", marks(set, names))?;
    }
    writeln!(out, "\t\t\t {}", marks(set, "IDOReq:8 IDOCompl LTR EmergencyPowerReductionReq"))?;
    let flush = pick(&["Disabled", "Via message A", "Via message B", "Via WAKE#"], set >> 13 & 3);
    writeln!(out, "\t\t\t {} OBFF {flush}, {}", marks(set, "10BitTagReq:12"), marks(set, "EETLPPrefixBlk:15"))
}

/// Link Capabilities 2, Link Control 2, and Link Status 2 (sections 7.5.3.18 to 20).
fn second_link(out: Out, kind: u32, shown: bool, have: u32, set: u32, state: u32) -> io::Result<()> {
    let level = |bit: bool| if bit { "-3.5dB" } else { "-6dB" };
    if shown && have != 0 {
        let speeds = match have >> 1 & 127 {
            0 => "Unknown".into(),
            1 => "2.5GT/s".into(),
            64.. => "RsvdP".into(),
            all => format!("2.5-{}", pick(&SPEEDS, all.ilog2() + 1)),
        };
        writeln!(out, "\t\tLnkCap2: Supported Link Speeds: {speeds}, {}", marks(have, "Crosslink:8 Retimer:23 2Retimers DRS:31"))?;
    }
    if shown {
        let speed = match set & 15 {
            0 => "2.5GT/s",
            n if n < 7 => pick(&SPEEDS, n),
            _ => "Unknown",
        };
        write!(out, "\t\tLnkCtl2: Target Link Speed: {speed}, {}", marks(set, "EnterCompliance:4 SpeedDis"))?;
        if kind == DOWNSTREAM {
            write!(out, ", Selectable De-emphasis: {}", level(set & 64 != 0))?;
        }
        let margin = match set >> 7 & 7 {
            0 => "Normal Operating Range",
            1 => "800-1200mV(full-swing)/400-700mV(half-swing)",
            2..=5 => "200-400mV(full-swing)/100-200mV(half-swing)",
            _ => "Unknown",
        };
        writeln!(out, "\n\t\t\t Transmit Margin: {margin}, {}", marks(set, "EnterModifiedCompliance:10 ComplianceSOS"))?;
        let preset = pick(
            &[
                "-6dB de-emphasis, 0dB preshoot",
                "-3.5dB de-emphasis, 0dB preshoot",
                "-4.4dB de-emphasis, 0dB preshoot",
                "-2.5dB de-emphasis, 0dB preshoot",
                "0dB de-emphasis, 0dB preshoot",
                "0dB de-emphasis, 1.9dB preshoot",
                "0dB de-emphasis, 2.5dB preshoot",
                "-6.0dB de-emphasis, 3.5dB preshoot",
                "-3.5dB de-emphasis, 3.5dB preshoot",
                "0dB de-emphasis, 3.5dB preshoot",
                "Unknown",
            ],
            set >> 12,
        );
        writeln!(out, "\t\t\t Compliance Preset/De-emphasis: {preset}")?;
    }
    writeln!(
        out,
        "\t\tLnkSta2: Current De-emphasis Level: {}, {}",
        level(state & 1 != 0),
        marks(state, "EqualizationComplete:1 EqualizationPhase1")
    )?;
    writeln!(out, "\t\t\t {}", marks(state, "EqualizationPhase2:3 EqualizationPhase3 LinkEqualizationRequest"))?;
    let cross = pick(&["unsupported", "Upstream Port", "Downstream Port", "incomplete"], state >> 8 & 3);
    write!(out, "\t\t\t {} CrosslinkRes: {cross}", marks(state, "Retimer:6 2Retimers"))?;
    if have & 1 << 31 != 0 && matches!(kind, ROOT | DOWNSTREAM | FROM_PCI) {
        let below = [
            "Link Down - Not Determined",
            "Link Down - Not Present",
            "Link Down - Present",
            "Reserved",
            "Link Up - Present",
            "Link Up - Present and DRS Received",
            "Reserved",
        ];
        write!(out, ", {}\n\t\t\t DownstreamComp: {}", marks(state, "DRS:15"), pick(&below, state >> 12 & 7))?;
    }
    writeln!(out)
}

/// The lines below an extended capability. `kind` is that of the function's
/// Express capability.
pub fn extended(out: Out, f: &Function, at: usize, kind: u32, places: bool) -> io::Result<()> {
    let holds = |size: usize| at + size <= f.known.min(4096);
    let long = |offset| f.long(at + offset);
    let word = |offset| u32::from(f.word(at + offset));
    match f.word(at) {
        1 if holds(44) => errors(out, f, at, matches!(kind, ROOT | COLLECTOR) && holds(56)),
        2 | 9 if holds(28) => channels(out, f, at),
        0x0d if holds(8) => {
            let names = "SrcValid:0 TransBlk ReqRedir CmpltRedir UpstreamFwd EgressCtrl DirectTrans";
            writeln!(out, "\t\tACSCap:\t{}", marks(word(4), names))?;
            writeln!(out, "\t\tACSCtl:\t{}", marks(word(6), names))
        }
        0x0e if holds(8) => {
            let (have, set) = (word(4), word(6));
            writeln!(out, "\t\tARICap:\t{}, Next Function: {}", marks(have, "MFVC:0 ACS"), have >> 8)?;
            writeln!(out, "\t\tARICtl:\t{}, Function Group: {}", marks(set, "MFVC:0 ACS"), set >> 4 & 7)
        }
        0x0f if holds(8) => {
            let set = word(6);
            writeln!(out, "\t\tATSCap:\tInvalidate Queue Depth: {:02x}", word(4) & 31)?;
            let unit = set & 31;
            writeln!(out, "\t\tATSCtl:\t{}, Smallest Translation Unit: {unit:02x}", marks(set, "Enable:15"))
        }
        0x10 if holds(64) => virtualization(out, f, at),
        0x13 if holds(16) => {
            writeln!(out, "\t\tPRICtl: {}", marks(word(4), "Enable:0 Reset"))?;
            writeln!(out, "\t\tPRISta: {}", marks(word(6), "RF:0 UPRGI Stopped:8 PASID:15"))?;
            let (most, now) = (long(8), long(12));
            writeln!(out, "\t\tPage Request Capacity: {most:08x}, Page Request Allocation: {now:08x}")
        }
        0x17 if holds(8) => {
            let have = long(4);
            for (bit, line) in [
                (1, "Interrupt vector mode supported"),
                (2, "Device specific mode supported"),
                (8, "Extended requester support"),
            ] {
                if have >> bit & 1 != 0 {
                    writeln!(out, "\t\t{line}")?;
                }
            }
            match have >> 9 & 3 {
                0 => writeln!(out, "\t\tNo steering table available"),
                1 => writeln!(out, "\t\tSteering table in TPH capability structure"),
                2 => writeln!(out, "\t\tSteering table in MSI-X table"),
                _ => writeln!(out, "\t\tReserved steering table location"),
            }
        }
        0x18 if holds(8) => {
            for (name, latency) in [("", word(4)), ("no ", word(6))] {
                let scale = 1u32.wrapping_shl(5 * (latency >> 10 & 7));
                let time = u64::from(latency & 0x3ff) * u64::from(scale);
                writeln!(out, "\t\tMax {name}snoop latency: {time}ns")?;
            }
            Ok(())
        }
        0x19 if holds(12) => {
            writeln!(out, "\t\tLnkCtl3: {}", marks(long(4), "LnkEquIntrruptEn:1 PerformEqu:0"))?;
            let errors = long(8);
            let bad: Vec<_> = (0..16).filter(|n| errors >> n & 1 != 0).collect();
            if bad.is_empty() {
                return writeln!(out, "\t\tLaneErrStat: 0");
            }
            write!(out, "\t\tLaneErrStat: LaneErr at lane:")?;
            for lane in bad {
                write!(out, " {lane}")?;
            }
            writeln!(out)
        }
        0x1b if holds(8) => {
            let have = word(4);
            let width = have >> 8 & 31;
            writeln!(out, "\t\tPASIDCap: {}, Max PASID Width: {width:02x}", marks(have, "Exec:1 Priv"))?;
            writeln!(out, "\t\tPASIDCtl: {}", marks(word(6), "Enable:0 Exec Priv"))
        }
        0x1d if holds(12) => containment(out, word(4), word(6), word(8), word(10)),
        0x1e if holds(16) => substates(out, long(4), long(8), long(12)),
        0x1f if holds(12) => {
            let (have, set) = (long(4), long(8));
            let grain = |n: u32, none: &str| match n >> 8 & 255 {
                0 => none.to_owned(),
                255 => "Greater than 254ns".into(),
                n => format!("{n}ns"),
            };
            writeln!(out, "\t\tPTMCap: {}", marks(have, "Requester:0 Responder Root"))?;
            writeln!(out, "\t\tPTMClockGranularity: {}", grain(have, "Unimplemented"))?;
            writeln!(out, "\t\tPTMControl: {}", marks(set, "Enabled:0 RootSelected"))?;
            writeln!(out, "\t\tPTMEffectiveGranularity: {}", grain(set, "Unknown"))
        }
        _ => {
            let port = matches!(kind, ROOT | UPSTREAM | DOWNSTREAM);
            newer::show(out, f, at, port, places)
        }
    }
}

/// Advanced Error Reporting (section 7.8.4).
fn errors(out: Out, f: &Function, at: usize, root: bool) -> io::Result<()> {
    for (name, offset) in [("UESta", 4), ("UEMsk", 8), ("UESvrt", 12)] {
        let bits = f.long(at + offset);
        writeln!(out, "\t\t{name}:\t{}", marks(bits, "DLP:4 SDES TLP:12 FCP CmpltTO CmpltAbrt UnxCmplt RxOF MalfTLP"))?;
        writeln!(out, "\t\t\t{}", marks(bits, "ECRC:19 UnsupReq ACSViol UncorrIntErr BlockedTLP AtomicOpBlocked TLPBlockedErr"))?;
        writeln!(out, "\t\t\t{}", marks(bits, "PoisonTLPBlocked:26 DMWrReqBlocked IDECheck MisIDETLP PCRC_CHECK TLPXlatBlocked"))?;
    }
    for (name, offset) in [("CESta", 16), ("CEMsk", 20)] {
        let names = "RxErr:0 BadTLP:6 BadDLLP Rollover Timeout:12 AdvNonFatalErr CorrIntErr HeaderOF";
        writeln!(out, "\t\t{name}:\t{}", marks(f.long(at + offset), names))?;
    }
    let set = f.long(at + 24);
    writeln!(out, "\t\tAERCap:\tFirst Error Pointer: {:02x}, {}", set & 31, marks(set, "ECRCGenCap:5 ECRCGenEn ECRCChkCap ECRCChkEn"))?;
    writeln!(out, "\t\t\t{}", marks(set, "MultHdrRecCap:9 MultHdrRecEn TLPPfxPres HdrLogCap"))?;
    write!(out, "\t\tHeaderLog:")?;
    for i in 0..4 {
        write!(out, " {:08x}", f.long(at + 28 + 4 * i))?;
    }
    writeln!(out)?;
    if root {
        let state = f.long(at + 48);
        writeln!(out, "\t\tRootCmd: {}", marks(f.long(at + 44), "CERptEn:0 NFERptEn FERptEn"))?;
        writeln!(out, "\t\tRootSta: {}", marks(state, "CERcvd:0 MultCERcvd UERcvd MultUERcvd"))?;
        writeln!(out, "\t\t\t {} IntMsgNum {}", marks(state, "FirstFatal:4 NonFatalMsg FatalMsg"), state >> 27)?;
        let (minor, major) = (f.word(at + 52), f.word(at + 54));
        writeln!(out, "\t\tErrorSrc: ERR_COR: {minor:04x} ERR_FATAL/NONFATAL: {major:04x}")?;
    }
    Ok(())
}

/// Virtual channels (section 7.9.1).
fn channels(out: Out, f: &Function, at: usize) -> io::Result<()> {
    const WAYS: [&str; 6] = ["Fixed", "WRR32", "WRR64", "WRR128", "TWRR128", "WRR256"];
    // The ways to share that a set of bits names, those without a name by number.
    let ways = |bits: u32, known: usize| {
        let mut text = String::new();
        for i in 0..8 {
            let set = bits >> i & 1 != 0;
            if i < known {
                text += &format!(" {}{}", WAYS[i], on(set));
            } else if set {
                text += &format!(" ??{i}+");
            }
        }
        text
    };
    let way = |n: u32, known: usize| match n as usize {
        n if n < known => WAYS[n].to_owned(),
        n => format!("??{n}"),
    };
    let end = f.known.min(4096);
    let (first, second) = (f.long(at + 4), f.long(at + 8));
    let clock = match first >> 8 & 3 {
        0 => "100ns".to_owned(),
        n => format!("??{n}"),
    };
    writeln!(out, "\t\tCaps:\tLPEVC={} RefClk={clock} PATEntryBits={}", first >> 4 & 7, 1 << (first >> 10 & 3))?;
    writeln!(out, "\t\tArb:\t{}", ways(second & 255, 4).trim_start())?;
    let set = u32::from(f.word(at + 12));
    writeln!(out, "\t\tCtrl:\tArbSelect={}", way(set >> 1 & 7, 4))?;
    writeln!(out, "\t\tStatus:\t{}", marks(f.word(at + 14).into(), "InProgress:0"))?;
    if second >> 24 != 0 {
        let table = at + 16 * (second >> 24) as usize;
        writeln!(out, "\t\tPort Arbitration Table [{table:03x}] <?>")?;
    }
    for i in 0..=(first & 7) as usize {
        let at = at + 16 + 12 * i;
        write!(out, "\t\tVC{i}:\t")?;
        if at + 12 > end {
            return writeln!(out, "<unreadable>");
        }
        let (have, set) = (f.long(at), f.long(at + 4));
        writeln!(out, "Caps:\tPATOffset={:02x} MaxTimeSlots={} {}", have >> 24, (have >> 16 & 127) + 1, marks(have, "RejSnoopTrans:15"))?;
        writeln!(out, "\t\t\tArb:\t{}", ways(have & 255, 6).trim_start())?;
        let share = way(set >> 17 & 7, 6);
        writeln!(out, "\t\t\tCtrl:\t{} ID={} ArbSelect={share} TC/VC={:02x}", marks(set, "Enable:31"), set >> 24 & 7, set & 255)?;
        writeln!(out, "\t\t\tStatus:\t{}", marks(f.word(at + 10).into(), "NegoPending:1 InProgress:0"))?;
        if have >> 24 != 0 {
            writeln!(out, "\t\t\tPort Arbitration Table <?>")?;
        }
    }
    Ok(())
}

/// Single Root I/O Virtualization (section 9.3.3).
fn virtualization(out: Out, f: &Function, at: usize) -> io::Result<()> {
    let word = |offset| f.word(at + offset);
    let long = |offset| f.long(at + offset);
    let have = long(4);
    writeln!(out, "\t\tIOVCap:\t{} IntMsgNum {}", marks(have, "Migration:0 10BitTagReq:2"), have >> 21)?;
    let names = "Enable:0 Migration Interrupt MSE ARIHierarchy 10BitTagReq";
    writeln!(out, "\t\tIOVCtl:\t{}", marks(word(8).into(), names))?;
    writeln!(out, "\t\tIOVSta:\t{}", marks(word(10).into(), "Migration:0"))?;
    let (first, total, now) = (word(12), word(14), word(16));
    let link = f.raw[at + 18];
    writeln!(out, "\t\tInitial VFs: {first}, Total VFs: {total}, Number of VFs: {now}, Function Dependency Link: {link:02x}")?;
    let (offset, stride, device) = (word(20), word(22), word(26));
    writeln!(out, "\t\tVF offset: {offset}, stride: {stride}, Device ID: {device:04x}")?;
    let (able, page) = (long(28), long(32));
    writeln!(out, "\t\tSupported Page Size: {able:08x}, System Page Size: {page:08x}")?;
    let mut i = 0;
    while i < 6 {
        let (bar, low) = (i, long(36 + 4 * i));
        i += 1;
        if matches!(low, 0 | 0xffff_ffff) {
            continue;
        }
        write!(out, "\t\tRegion {bar}: Memory at ")?;
        let wide = low >> 1 & 3 == 2;
        if wide && i < 6 {
            write!(out, "{:08x}", long(36 + 4 * i))?;
            i += 1;
        }
        let width = if low & 6 == 0 { "32" } else { "64" };
        let prefix = if low & 8 != 0 { "" } else { "non-" };
        writeln!(out, "{:08x} ({width}-bit, {prefix}prefetchable)", low & !15)?;
    }
    let state = long(60);
    writeln!(out, "\t\tVF Migration: offset: {:08x}, BIR: {}", state & !7, state & 7)
}

/// Downstream Port Containment (section 7.9.14).
fn containment(out: Out, have: u32, set: u32, state: u32, source: u32) -> io::Result<()> {
    writeln!(
        out,
        "\t\tDpcCap:\tIntMsgNum {}, {} RP PIO Log {}, {}",
        have & 31,
        marks(have, "RPExt:5 PoisonedTLP SwTrigger"),
        have >> 8 & 15,
        marks(have, "DL_ActiveErr:12")
    )?;
    let names = "Cmpl:2 INT ErrCor PoisonedTLP SwTrigger DL_ActiveErr";
    writeln!(out, "\t\tDpcCtl:\tTrigger:{} {}", set & 3, marks(set, names))?;
    writeln!(
        out,
        "\t\tDpcSta:\t{} Reason:{:02} {} TriggerExt:{:02} RP PIO ErrPtr:{:02x}",
        marks(state, "Trigger:0"),
        state >> 1 & 3,
        marks(state, "INT:3 RPBusy"),
        state >> 5 & 3,
        state >> 8 & 31
    )?;
    writeln!(out, "\t\tSource:\t{source:04x}")
}

/// L1 PM Substates (section 7.8.3). The times belong to L1.2 alone.
fn substates(out: Out, have: u32, first: u32, second: u32) -> io::Result<()> {
    let time = |value: u32, scale: u32| match scale {
        0 => format!("{}us", 2 * value),
        1 => format!("{}us", 10 * value),
        2 => format!("{}us", 100 * value),
        _ => "<error>".to_owned(),
    };
    let timed = have & 5 != 0;
    writeln!(out, "\t\tL1SubCap: {}", marks(have, "PCI-PM_L1.2:0 PCI-PM_L1.1 ASPM_L1.2 ASPM_L1.1 L1_PM_Substates"))?;
    if timed {
        let on = time(have >> 19 & 31, have >> 16 & 3);
        writeln!(out, "\t\t\t  PortCommonModeRestoreTime={}us PortTPowerOnTime={on}", have >> 8 & 255)?;
    }
    writeln!(out, "\t\tL1SubCtl1: {}", marks(first, "PCI-PM_L1.2:0 PCI-PM_L1.1 ASPM_L1.2 ASPM_L1.1"))?;
    if timed {
        write!(out, "\t\t\t   T_CommonMode={}us", first >> 8 & 255)?;
        if have & 4 != 0 {
            let limit = u64::from(first >> 16 & 0x3ff);
            match first >> 29 {
                scale @ 0..=5 => write!(out, " LTR1.2_Threshold={}ns", limit << (5 * scale))?,
                _ => write!(out, " LTR1.2_Threshold=<error>")?,
            }
        }
        writeln!(out)?;
    }
    write!(out, "\t\tL1SubCtl2:")?;
    if timed {
        write!(out, " T_PwrOn={}", time(second >> 3 & 31, second & 3))?;
    }
    writeln!(out)
}
