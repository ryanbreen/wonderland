//! -d: the registers that a driver hands over. The ones of Intel's e1000,
//! e1000e, and igb and of Broadcom's tg3 are named, by the makers' published
//! data sheets; the others are shown as bytes.
use crate::device::{run, Driver};
use crate::eeprom::dump;
use crate::igb::REGISTERS;
use crate::kernel::Tool;
use crate::old::{at, call, record};
use crate::words::{usage, Words};
use bu_netcfg::{refuse, Result};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

/// A part of a register: its label, its lowest bit, how many bits it has, and
/// the words for its values.
type Field = (&'static str, u32, u32, &'static [&'static str]);
const ABLE: &[&str] = &["disabled", "enabled"];
const NO_YES: &[&str] = &["no", "yes"];
const SPEED: &[&str] = &["10Mb/s", "100Mb/s", "1000Mb/s", "not used"];
const LEAST: &[&str] = &["1/2", "1/4", "1/8", "reserved"];
const SIZES: [&str; 8] = ["2048", "1024", "512", "256", "reserved", "16384", "8192", "4096"];

const CONTROL: [Field; 11] = [
    ("Endian mode (buffers)", 1, 1, &["little", "big"]),
    ("Link reset", 3, 1, &["normal", "reset"]),
    ("Set link up", 6, 1, &["0", "1"]),
    ("Invert Loss-Of-Signal", 7, 1, NO_YES),
    ("Receive flow control", 27, 1, ABLE),
    ("Transmit flow control", 28, 1, ABLE),
    ("VLAN mode", 30, 1, ABLE),
    ("Auto speed detect", 5, 1, ABLE),
    ("Speed select", 8, 2, SPEED),
    ("Force speed", 11, 1, NO_YES),
    ("Force duplex", 12, 1, NO_YES),
];
const STATUS: [Field; 4] = [
    ("Duplex", 0, 1, &["half", "full"]),
    ("Link up", 1, 1, &["no link config", "link config"]),
    ("TBI mode", 5, 1, ABLE),
    ("Link speed", 6, 2, SPEED),
];
const RECEIVE: [Field; 11] = [
    ("Receiver", 1, 1, ABLE),
    ("Store bad packets", 2, 1, ABLE),
    ("Unicast promiscuous", 3, 1, ABLE),
    ("Multicast promiscuous", 4, 1, ABLE),
    ("Long packet", 5, 1, ABLE),
    ("Descriptor minimum threshold size", 8, 2, LEAST),
    ("Broadcast accept mode", 15, 1, &["ignore", "accept"]),
    ("VLAN filter", 18, 1, ABLE),
    ("Canonical form indicator", 19, 1, ABLE),
    ("Discard pause frames", 22, 1, &["filtered", "ignored"]),
    ("Pass MAC control frames", 23, 1, &["don't pass", "pass"]),
];
const TRANSMIT: [Field; 4] = [
    ("Transmitter", 1, 1, ABLE),
    ("Pad short packets", 3, 1, ABLE),
    ("Software XOFF Transmission", 22, 1, ABLE),
    ("Re-transmit on late collision", 24, 1, ABLE),
];
/// The first PHY that these ports had, by its maker's data sheet (88E1000).
const PHY_STATUS: [Field; 10] = [
    ("Jabber", 0, 1, NO_YES),
    ("Polarity", 1, 1, &["normal", "reverse"]),
    ("Downshifted", 5, 1, NO_YES),
    ("MDI/MDIX", 6, 1, &["MDI", "MDIX"]),
    (
        "Cable Length Estimate",
        7,
        3,
        &[
            "0-50 meters",
            "50-80 meters",
            "80-110 meters",
            "110-140 meters",
            "140+ meters",
            "unknown meters",
            "unknown meters",
            "unknown meters",
        ],
    ),
    ("Link State", 10, 1, &["Down", "Up"]),
    ("Speed & Duplex Resolved", 11, 1, &["No", "Yes"]),
    ("Page Received", 12, 1, &["No", "Yes"]),
    ("Duplex", 13, 1, &["Half", "Full"]),
    ("Speed", 14, 2, &["10 mbps", "100 mbps", "1000 mbps", "unknown mbps"]),
];
const PHY_CONTROL: [Field; 10] = [
    ("Jabber function", 0, 1, &["enabled", "disabled"]),
    ("Auto-polarity", 1, 1, ABLE),
    ("SQE Test", 2, 1, ABLE),
    ("CLK125", 4, 1, &["enabled", "disabled"]),
    ("Auto-MDIX", 5, 2, &["force MDI", "force MDIX", "1000 auto, 10/100 MDI", "auto"]),
    ("Extended 10Base-T Distance", 7, 1, ABLE),
    ("100Base-TX Interface", 8, 1, &["MII", "5-bit"]),
    ("Scrambler", 9, 1, &["enabled", "disabled"]),
    ("Force Link Good", 10, 1, &["disabled", "forced"]),
    ("Assert CRS on Transmit", 11, 1, ABLE),
];
const NEWER_CONTROL: [Field; 10] = [
    ("Invert Loss-Of-Signal", 7, 1, NO_YES),
    ("Receive flow control", 27, 1, ABLE),
    ("Transmit flow control", 28, 1, ABLE),
    ("VLAN mode", 30, 1, ABLE),
    ("Set link up", 6, 1, &["0", "1"]),
    ("D3COLD WakeUp capability advertisement", 20, 1, ABLE),
    ("Auto speed detect", 5, 1, ABLE),
    ("Speed select", 8, 2, SPEED),
    ("Force speed", 11, 1, NO_YES),
    ("Force duplex", 12, 1, NO_YES),
];
const NEWER_STATUS: [Field; 6] = [
    ("Duplex", 0, 1, &["half", "full"]),
    ("Link up", 1, 1, &["no link config", "link config"]),
    ("Transmission", 4, 1, &["on", "paused"]),
    ("DMA clock gating", 31, 1, ABLE),
    ("TBI mode", 5, 1, ABLE),
    ("Link speed", 6, 2, SPEED),
];
/// Another name that the output has for a field of igb.
const NEWER_FORM: Field = ("Cononical form indicator", 19, 1, ABLE);
const LOOP: Field = ("Loopback mode", 6, 2, &["normal", "MAC", "undefined", "SERDES"]);

/// Lines about registers. `width` is where values start, and `margin` how far
/// the parts of a register are moved in.
struct Lines {
    text: String,
    width: usize,
    margin: usize,
}
impl Lines {
    fn register(&mut self, offset: u32, label: &str, value: u32) {
        let width = self.width - 9;
        self.text.push_str(&format!("0x{offset:05X}: {label:<width$}0x{value:08X}\n"))
    }
    fn part(&mut self, label: &str, words: &str) {
        let (margin, width) = (self.margin, self.width - self.margin);
        let label = format!("{label}:");
        self.text.push_str(&format!("{:margin$}{label:<width$}{words}\n", ""))
    }
    fn parts(&mut self, value: u32, fields: &[Field]) {
        for (label, first, count, words) in fields {
            let i = value >> first & ((1 << count) - 1);
            self.part(label, words[i as usize])
        }
    }
    /// The size of a buffer, which the older family has a further bit for.
    fn received(&mut self, value: u32, further: bool) {
        let more = if further { value >> 23 & 4 } else { 0 };
        self.part("Receive buffer size", SIZES[(value >> 16 & 3 | more) as usize])
    }
}

/// The devices of the older family that sit on PCI Express.
fn express(id: u32) -> bool {
    matches!(id, 0x1049..=0x104d | 0x105e..=0x1060 | 0x107d..=0x107f | 0x108b..=0x108c | 0x1096
        | 0x1098 | 0x109a | 0x10a4..=0x10a5 | 0x10b9..=0x10bc | 0x10c4..=0x10c5)
}
/// The first device of the family, the 82542, which has fewer parts: its
/// speed is always the same.
const OLDEST: u32 = 0x1000;
const LATER: [&str; 7] = [
    "Auto speed detect",
    "Speed select",
    "Force speed",
    "Force duplex",
    "TBI mode",
    "Link speed",
    "Re-transmit on late collision",
];
/// `id` is the device's; the driver e1000e is for PCI Express alone.
fn older(id: u32, newer: bool, word: impl Fn(usize) -> u32) -> String {
    let mut l = Lines {
        text: "MAC Registers\n-------------\n".into(),
        width: 41,
        margin: 6,
    };
    let has = |fields: &[Field]| -> Vec<Field> {
        let known = |f: &&Field| id != OLDEST || !LATER.contains(&f.0);
        fields.iter().filter(known).copied().collect()
    };
    l.register(0, "CTRL (Device control register)", word(0));
    l.parts(word(0), &has(&CONTROL));
    let status = word(1);
    l.register(8, "STATUS (Device status register)", status);
    l.parts(status, &has(&STATUS));
    if newer || express(id) {
        l.part("Bus type", "PCI Express");
        l.part("Port number", if status & 0xc != 0 { "1" } else { "0" })
    } else if id != OLDEST {
        let bit = |bit: u32| status >> bit & 1 != 0;
        let (kind, speed) = match (bit(13), status >> 14 & 3) {
            (false, _) if bit(11) => ("PCI", "66MHz"),
            (false, _) => ("PCI", "33MHz"),
            (true, 0) => ("PCI-X", "66MHz"),
            (true, 1) => ("PCI-X", "100MHz"),
            (true, _) => ("PCI-X", "133MHz"),
        };
        l.part("Bus type", kind);
        l.part("Bus speed", speed);
        l.part("Bus width", if bit(12) { "64-bit" } else { "32-bit" })
    }
    l.register(0x100, "RCTL (Receive control register)", word(2));
    l.parts(word(2), &RECEIVE);
    l.received(word(2), id != OLDEST);
    l.register(0x2808, "RDLEN (Receive desc length)", word(3));
    l.register(0x2810, "RDH   (Receive desc head)", word(4));
    l.register(0x2818, "RDT   (Receive desc tail)", word(5));
    l.register(0x2820, "RDTR  (Receive delay timer)", word(6));
    l.register(0x400, "TCTL (Transmit ctrl register)", word(7));
    l.parts(word(7), &has(&TRANSMIT));
    l.register(0x3808, "TDLEN (Transmit desc length)", word(8));
    l.register(0x3810, "TDH   (Transmit desc head)", word(9));
    l.register(0x3818, "TDT   (Transmit desc tail)", word(10));
    l.register(0x3820, "TIDV  (Transmit delay timer)", word(11));
    let kind = match word(12) {
        0 => "M88",
        1 => "IGP",
        2 => "IGP2",
        _ => "unknown",
    };
    l.text.push_str(&format!("{:<41}{kind}\n", "PHY type:"));
    if word(12) == 0 {
        for (title, value, parts) in [
            ("M88 PHY STATUS REGISTER:", word(13), &PHY_STATUS),
            ("M88 PHY CONTROL REGISTER:", word(17), &PHY_CONTROL),
        ] {
            l.text.push_str(&format!("{title:<41}0x{value:08X}\n"));
            l.parts(value, parts)
        }
    }
    l.text
}
fn igb(data: &[u8]) -> String {
    let word = |i: usize| at(data, 4 * i);
    let mut l = Lines {
        text: String::new(),
        width: 54,
        margin: 7,
    };
    l.register(0, "CTRL (Device control register)", word(0));
    l.parts(word(0), &NEWER_CONTROL);
    l.register(8, "STATUS (Device status register)", word(1));
    l.parts(word(1), &NEWER_STATUS);
    l.part("Bus type", "PCI Express");
    let receive = word(32);
    l.register(0x100, "RCTL (Receive control register)", receive);
    for field in RECEIVE {
        let same = field.1 != NEWER_FORM.1;
        l.parts(receive, &[if same { field } else { NEWER_FORM }])
    }
    l.parts(receive, &[LOOP]);
    l.received(receive, false);
    l.register(0x2808, "RDLEN  (Receive desc length)", word(137));
    l.register(0x2810, "RDH    (Receive desc head)", word(141));
    l.register(0x2818, "RDT    (Receive desc tail)", word(145));
    l.register(0x400, "TCTL (Transmit ctrl register)", word(38));
    l.parts(word(38), &TRANSMIT);
    l.register(0x3808, "TDLEN       (Transmit desc length)", word(219));
    l.register(0x3810, "TDH         (Transmit desc head)", word(223));
    l.register(0x3818, "TDT         (Transmit desc tail)", word(227));
    for (offset, step, count, first, name, words) in REGISTERS {
        // A driver may hand over fewer than all.
        let count = count.min((data.len() as u32 / 4).saturating_sub(first));
        for i in 0..count {
            let digits = name.matches('#').count();
            let label = format!("{name:<11} ({words})");
            let label = match digits {
                0 => label,
                _ => label.replace(&"#".repeat(digits), &format!("{i:0digits$}")),
            };
            l.register(offset + step * i, &label, word((first + i) as usize))
        }
    }
    l.text
}
fn tg3(data: &[u8]) -> String {
    let mut text = String::from("Offset\tValue\n------\t----------\n");
    for i in 0..data.len() / 4 {
        let value = at(data, 4 * i);
        if value != 0 {
            text.push_str(&format!("0x{:04x}\t0x{value:08x}\n", 4 * i))
        }
    }
    text + "\n"
}
/// What is known of a driver's registers, if that is anything.
fn known(driver: &[u8], version: u32, data: &[u8]) -> Option<String> {
    let word = |i: usize| at(data, 4 * i);
    let id = version & 0xffff;
    match driver {
        b"tg3" => Some(tg3(data)),
        b"e1000" | b"e1000e" if version >> 24 == 1 => Some(older(id, driver == b"e1000e", word)),
        b"igb" if version >> 24 == 1 => Some(igb(data)),
        _ => None,
    }
}
/// -d.
pub fn show(tool: &mut Tool, words: Words) -> Result<()> {
    let (mut raw, mut hex, mut file) = (false, false, None);
    if words.len() % 2 != 0 {
        return Err(usage(""));
    }
    for pair in words.chunks_exact(2) {
        match (pair[0], pair[1]) {
            (b"raw", b"on") => raw = true,
            (b"raw", b"off") => raw = false,
            (b"hex", b"on") => hex = true,
            (b"hex", b"off") => hex = false,
            (b"file", name) => file = Some(name),
            _ => return Err(usage("")),
        }
    }
    let driver = Driver::read(tool, 72)?;
    let size = driver.registers().min(1 << 24);
    let mut data = record(&[call::REGISTERS, 0, size], 12 + size as usize);
    run(tool, &mut data, "Cannot get register dump", 74)?;
    let version = at(&data, 4);
    let end = (at(&data, 8) as usize).min(size as usize);
    let mut data = data.split_off(12);
    data.truncate(end);
    if raw {
        return tool.out.write_all(&data);
    }
    // Registers that were kept with `raw on` are read by the same rules.
    if let Some(file) = file {
        data = std::fs::read(OsStr::from_bytes(file)).map_err(|e| {
            let why = crate::device::reason(&e);
            refuse([b"Can't open '", file, b"': ", why.as_bytes(), b"\n"].concat(), 75)
        })?
    }
    let text = if hex { None } else { known(driver.name(), version, &data) };
    let text = text.unwrap_or_else(|| dump(0, &data));
    tool.out.write_all(text.as_bytes())
}
