//! QSFP modules, of four lanes: SFF-8636.
use crate::json::{Json, Object};
use crate::kernel::Tool;
use crate::module::{
    connector, current, extended, half, key, light, short, technology, volts, warmth,
    Place, Sheet, COPPER, LEVELS, UNKNOWN,
};
use bu_netcfg::Result;

/// Byte 2: the module has no pages but the first.
const FLAT: u8 = 1 << 2;
/// Byte 131: the codes of byte 192 say more.
const EXTENDED: u8 = 1 << 7;
/// Byte 220: received light is an average.
const AVERAGE: u8 = 1 << 3;
/// Table 6-17: a byte, a bit, and the words.
const TYPES: [(usize, u8, &str); 42] = [
    (3, 6, "10G Ethernet: 10G Base-LRM"),
    (3, 5, "10G Ethernet: 10G Base-LR"),
    (3, 4, "10G Ethernet: 10G Base-SR"),
    (3, 3, "40G Ethernet: 40G Base-CR4"),
    (3, 2, "40G Ethernet: 40G Base-SR4"),
    (3, 1, "40G Ethernet: 40G Base-LR4"),
    (3, 0, "40G Ethernet: 40G Active Cable (XLPPI)"),
    (4, 3, "40G OTN (OTU3B/OTU3C)"),
    (4, 2, "SONET: OC-48, long reach"),
    (4, 1, "SONET: OC-48, intermediate reach"),
    (4, 0, "SONET: OC-48, short reach"),
    (5, 5, "SAS 6.0G"),
    (5, 4, "SAS 3.0G"),
    (6, 3, "Ethernet: 1000BASE-T"),
    (6, 2, "Ethernet: 1000BASE-CX"),
    (6, 1, "Ethernet: 1000BASE-LX"),
    (6, 0, "Ethernet: 1000BASE-SX"),
    (7, 7, "FC: very long distance (V)"),
    (7, 6, "FC: short distance (S)"),
    (7, 5, "FC: intermediate distance (I)"),
    (7, 4, "FC: long distance (L)"),
    (7, 3, "FC: medium distance (M)"),
    (7, 1, "FC: Longwave laser (LC)"),
    (7, 0, "FC: Electrical inter-enclosure (EL)"),
    (8, 7, "FC: Electrical intra-enclosure (EL)"),
    (8, 6, "FC: Shortwave laser w/o OFC (SN)"),
    (8, 5, "FC: Shortwave laser with OFC (SL)"),
    (8, 4, "FC: Longwave laser (LL)"),
    (9, 7, "FC: Twin Axial Pair (TW)"),
    (9, 6, "FC: Twisted Pair (TP)"),
    (9, 5, "FC: Miniature Coax (MI)"),
    (9, 4, "FC: Video Coax (TV)"),
    (9, 3, "FC: Multimode, 62.5m (M6)"),
    (9, 2, "FC: Multimode, 50m (M5)"),
    (9, 1, "FC: Multimode, 50um (OM3)"),
    (9, 0, "FC: Single Mode (SM)"),
    (10, 7, "FC: 1200 MBytes/sec"),
    (10, 6, "FC: 800 MBytes/sec"),
    (10, 5, "FC: 1600 MBytes/sec"),
    (10, 4, "FC: 400 MBytes/sec"),
    (10, 2, "FC: 200 MBytes/sec"),
    (10, 0, "FC: 100 MBytes/sec"),
];
/// The extended codes as this family has them: with the speed first, and the
/// ones for four lanes.
fn wider(code: u8) -> String {
    let (speed, name) = match code {
        0x03 => ("100G", "100G Base-LR4"),
        0x04 => ("100G", "100G Base-ER4"),
        0x05 => ("100G", "100G Base-SR10"),
        0x06 => ("100G", "100G CWDM4 MSA with FEC"),
        0x07 => ("100G", "100G PSM4 Parallel SMF"),
        0x09 => ("100G", "100G CWDM4 MSA without FEC"),
        0x10 => ("40G", "40G Base-ER4"),
        0x11 => ("4x10G", "10G Base-SR"),
        0x12 => ("40G", "40G PSM4 Parallel SMF"),
        0x13 => ("", "G959.1 profile P1I1-2D1 (10709 MBd, 2km, 1310nm SM)"),
        0x14 => ("", "G959.1 profile P1S1-2D2 (10709 MBd, 40km, 1550nm SM)"),
        0x15 => ("", "G959.1 profile P1L1-2D2 (10709 MBd, 80km, 1550nm SM)"),
        0x16 => ("10G", "10G Base-T with SFI electrical interface"),
        0x17 => ("100G", "100G CLR4"),
        0x1c => return "10GBASE-T Short Reach (30 meters)".into(),
        c => match (c, extended(c)) {
            (_, None) => return format!("({UNKNOWN})"),
            (0x01..=0x0b | 0x18 | 0x19, Some(name)) => ("100G", name),
            (0x0c | 0x0d, Some(name)) => ("25G", name),
            (_, Some(name)) => return name.into(),
        },
    };
    let gap = if speed.is_empty() { "" } else { " " };
    format!("{speed}{gap}Ethernet: {name}")
}
fn encoding(code: u8) -> &'static str {
    const NAMES: [&str; 9] = [
        "unspecified",
        "8B/10B",
        "4B/5B",
        "NRZ",
        "SONET Scrambled",
        "64B/66B",
        "Manchester",
        "256B/257B (transcoded FEC-enabled data)",
        "PAM4",
    ];
    NAMES.get(code as usize).copied().unwrap_or(UNKNOWN)
}
fn revision(code: u8) -> &'static str {
    match code {
        0 => "Revision not specified",
        1 | 2 => "SFF-8436 Rev 4.8 or earlier",
        3 => "SFF-8636 Rev 1.3 or earlier",
        4 => "SFF-8636 Rev 1.4",
        5 => "SFF-8636 Rev 1.5",
        6 => "SFF-8636 Rev 2.0",
        7 => "SFF-8636 Rev 2.5/2.6/2.7",
        _ => "Unallocated",
    }
}
/// Byte 129: the class of power, and the clocks that are recovered.
fn abilities(s: &mut Sheet, code: u8, power: u8) {
    const LABEL: &str = "Extended identifier";
    let watts = match (code & 3, code >> 6) {
        (1, _) => "4.0W",
        (2, _) => "4.5W",
        (3, _) => "5.0W",
        (_, 0) => "1.5W",
        (_, 1) => "2.0W",
        (_, 2) => "2.5W",
        _ => "3.5W",
    };
    let clock = |bit: u8, whose: &str| {
        let has = if code & bit != 0 { "CDR" } else { "No CDR" };
        let has = has.to_owned() + if code & bit != 0 { " present" } else { "" };
        format!("{has} in {whose}")
    };
    let high = if power & 4 != 0 { "" } else { "not " };
    let lines = [
        format!("{watts} max. Power consumption"),
        format!("{}, {}", clock(8, "TX"), clock(4, "RX")),
        format!(" High Power Class (> 3.5 W) {high}enabled"),
    ];
    s.line(LABEL, format_args!("0x{code:02x}"));
    for line in &lines {
        s.line(&format!("{LABEL} description"), line)
    }
    let mut o = Object::new();
    o.put("value", code);
    o.put("description", Json::from_iter(lines));
    s.json.put(key(LABEL), o)
}
/// Limits as four numbers, in the order of LEVELS.
pub fn four(page: &[u8], at: usize, of: impl Fn(u16) -> f64) -> [f64; 4] {
    [0, 2, 4, 6].map(|i| of(short(page, at + i)))
}
pub fn read(tool: &mut Tool, l: &[u8; 128], s: &mut Sheet) -> Result<()> {
    let u = &half(tool, Place::upper(0, 0), "")?;
    let limits = if l[2] & FLAT == 0 {
        Some(half(
            tool,
            Place::upper(3, 0),
            "Failed to read Upper Page 03h, driver error?\n",
        )?)
    } else {
        None
    };
    s.code("Identifier", l[0], crate::module::identifier(l[0]));
    abilities(s, u[1], l[93]);
    s.on_off("Power set", l[93] & 2 != 0);
    s.on_off("Power override", l[93] & 1 != 0);
    s.code("Connector", u[2], connector(u[2]));
    s.bytes("Transceiver codes", &u[3..11]);
    let mut types = vec![];
    if u[3] & EXTENDED != 0 {
        types.push(wider(u[64]))
    }
    types.extend(
        TYPES
            .iter()
            .filter(|t| u[t.0] >> t.1 & 1 != 0)
            .map(|t| t.2.to_string()),
    );
    if types.is_empty() {
        s.line("Transceiver type", "")
    }
    crate::sfp::list(s, "Transceiver type", &types);
    s.code("Encoding", u[11], encoding(u[11]));
    let rate = match u[12] {
        0xff => 250 * u32::from(u[94]),
        n => 100 * u32::from(n),
    };
    s.amount("BR Nominal", rate, "Mbps");
    s.put("Rate identifier", format_args!("0x{:02x}", u[13]), u[13]);
    s.amount("Length (SMF)", u[14].into(), "km");
    s.amount("Length (OM3)", 2 * u32::from(u[15]), "m");
    s.amount("Length (OM2)", u[16].into(), "m");
    s.amount("Length (OM1)", u[17].into(), "m");
    s.amount("Length (Copper or Active cable)", u[18].into(), "m");
    let how = u[19] >> 4;
    s.code("Transmitter technology", u[19] & 0xf0, technology(how));
    if how >= COPPER {
        for (speed, loss) in ["2.5", "5.0", "7.0", "12.9"].iter().zip(&u[58..62]) {
            s.amount(&format!("Attenuation at {speed}GHz"), (*loss).into(), "db")
        }
    } else {
        let nm = |v: f64| format!("{v:.4}nm");
        s.measured("Laser wavelength", f64::from(short(u, 58)) / 20.0, nm);
        s.measured("Laser wavelength tolerance", f64::from(short(u, 60)) / 200.0, nm)
    }
    s.letters("Vendor name", &u[20..36]);
    s.vendor(&u[37..40]);
    s.letters("Vendor PN", &u[40..56]);
    s.letters("Vendor rev", &u[56..58]);
    s.letters("Vendor SN", &u[68..84]);
    s.letters("Date code", &u[84..92]);
    s.put("Revision Compliance", revision(l[1]), revision(l[1]));
    // What each flag is, the byte and the bit that say whether it is raised at
    // all, and its byte with the lowest bit of its four.
    for (label, byte, bit, at, first) in [
        ("Rx loss of signal", 67, 1, 3, 0),
        ("Tx loss of signal", 67, 1, 3, 4),
        ("Rx loss of lock", 66, 4, 5, 0),
        ("Tx loss of lock", 66, 5, 5, 4),
        ("Tx fault", 67, 3, 4, 0),
        ("Tx adaptive eq fault", 65, 3, 4, 4),
    ] {
        if u[byte] >> bit & 1 != 0 {
            let lanes = (0..4).map(|i| l[at] >> (first + i) & 1 != 0);
            crate::cmis::flags(s, label, lanes.collect())
        }
    }
    let warm = |v: u16| f64::from(v as i16) / 256.0;
    let power = |v: u16| f64::from(v) / 10000.0;
    let bias = |v: u16| f64::from(v) / 500.0;
    s.measured("Module temperature", warm(short(l, 22)), warmth);
    s.measured("Module voltage", power(short(l, 26)), volts);
    s.yes_no("Alarm/warning flags implemented", limits.is_some());
    s.lanes("Laser tx bias current", &four(l, 42, bias), current);
    s.lanes("Transmit avg optical power", &four(l, 50, power), light);
    s.received(u[92] & AVERAGE != 0, &four(l, 34, power));
    let Some(t) = limits else {
        return Ok(());
    };
    // Four bits of a lane are its high and low alarm, and its high and low
    // warning; the first of two lanes has the upper half of a byte.
    for (label, from) in [("Laser bias current", 11), ("Laser tx power", 13), ("Laser rx power", 9)] {
        for (i, level) in LEVELS.iter().enumerate() {
            let lanes = [0, 1, 2, 3].map(|lane| {
                let half = l[from + lane / 2] >> (4 * (1 - lane % 2));
                half >> (3 - i) & 1 != 0
            });
            s.alarms(&format!("{label} {level}"), &lanes)
        }
    }
    for (label, byte) in [("Module temperature", 6), ("Module voltage", 7)] {
        for (i, level) in LEVELS.iter().enumerate() {
            s.on_off(&format!("{label} {level}"), l[byte] >> (7 - i) & 1 != 0)
        }
    }
    s.limits("Laser bias current", four(&t, 56, bias), current);
    s.limits("Laser output power", four(&t, 64, power), light);
    s.limits("Module temperature", four(&t, 0, warm), warmth);
    s.limits("Module voltage", four(&t, 16, power), volts);
    s.limits("Laser rx power", four(&t, 48, power), light);
    Ok(())
}
