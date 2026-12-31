//! SFP modules: SFF-8472.
use crate::json::Json;
use crate::kernel::Tool;
use crate::module::{
    connector, current, extended, half, light, short, volts, warmth, Place, Sheet, LEVELS, SECOND,
    UNKNOWN,
};
use bu_netcfg::Result;

/// The extended identifier of a module that tells of itself over its bus.
pub const BY_SERIAL: u8 = 4;
const PASSIVE: u8 = 1 << 2;
const ACTIVE: u8 = 1 << 3;
/// Bits of byte 92: whether it measures, how, and what it receives.
const MEASURES: u8 = 1 << 6;
const EXTERNAL: u8 = 1 << 4;
const AVERAGE: u8 = 1 << 3;
/// Of byte 93: it raises alarms.
const ALARMS: u8 = 1 << 7;

/// What a module is for: a byte, a bit, and the words (table 5-3).
const TYPES: [(usize, u8, &str); 57] = [
    (3, 7, "10G Ethernet: 10G Base-ER [SFF-8472 rev10.4 onwards]"),
    (3, 6, "10G Ethernet: 10G Base-LRM"),
    (3, 5, "10G Ethernet: 10G Base-LR"),
    (3, 4, "10G Ethernet: 10G Base-SR"),
    (3, 3, "Infiniband: 1X SX"),
    (3, 2, "Infiniband: 1X LX"),
    (3, 1, "Infiniband: 1X Copper Active"),
    (3, 0, "Infiniband: 1X Copper Passive"),
    (4, 7, "ESCON: ESCON MMF, 1310nm LED"),
    (4, 6, "ESCON: ESCON SMF, 1310nm Laser"),
    (4, 5, "SONET: OC-192, short reach"),
    (4, 4, "SONET: SONET reach specifier bit 1"),
    (4, 3, "SONET: SONET reach specifier bit 2"),
    (4, 2, "SONET: OC-48, long reach"),
    (4, 1, "SONET: OC-48, intermediate reach"),
    (4, 0, "SONET: OC-48, short reach"),
    (5, 6, "SONET: OC-12, single mode, long reach"),
    (5, 5, "SONET: OC-12, single mode, inter. reach"),
    (5, 4, "SONET: OC-12, short reach"),
    (5, 2, "SONET: OC-3, single mode, long reach"),
    (5, 1, "SONET: OC-3, single mode, inter. reach"),
    (5, 0, "SONET: OC-3, short reach"),
    (6, 7, "Ethernet: BASE-PX"),
    (6, 6, "Ethernet: BASE-BX10"),
    (6, 5, "Ethernet: 100BASE-FX"),
    (6, 4, "Ethernet: 100BASE-LX/LX10"),
    (6, 3, "Ethernet: 1000BASE-T"),
    (6, 2, "Ethernet: 1000BASE-CX"),
    (6, 1, "Ethernet: 1000BASE-LX"),
    (6, 0, "Ethernet: 1000BASE-SX"),
    (7, 7, "FC: very long distance (V)"),
    (7, 6, "FC: short distance (S)"),
    (7, 5, "FC: intermediate distance (I)"),
    (7, 4, "FC: long distance (L)"),
    (7, 3, "FC: medium distance (M)"),
    (7, 2, "FC: Shortwave laser, linear Rx (SA)"),
    (7, 1, "FC: Longwave laser (LC)"),
    (7, 0, "FC: Electrical inter-enclosure (EL)"),
    (8, 7, "FC: Electrical intra-enclosure (EL)"),
    (8, 6, "FC: Shortwave laser w/o OFC (SN)"),
    (8, 5, "FC: Shortwave laser with OFC (SL)"),
    (8, 4, "FC: Longwave laser (LL)"),
    (8, 3, "Active Cable"),
    (8, 2, "Passive Cable"),
    (8, 1, "FC: Copper FC-BaseT"),
    (9, 7, "FC: Twin Axial Pair (TW)"),
    (9, 6, "FC: Twisted Pair (TP)"),
    (9, 5, "FC: Miniature Coax (MI)"),
    (9, 4, "FC: Video Coax (TV)"),
    (9, 3, "FC: Multimode, 62.5um (M6)"),
    (9, 2, "FC: Multimode, 50um (M5)"),
    (9, 0, "FC: Single Mode (SM)"),
    (10, 7, "FC: 1200 MBytes/sec"),
    (10, 6, "FC: 800 MBytes/sec"),
    (10, 4, "FC: 400 MBytes/sec"),
    (10, 2, "FC: 200 MBytes/sec"),
    (10, 0, "FC: 100 MBytes/sec"),
];
/// Table 8-3: a byte, a bit, and the words.
const OPTIONS: [(usize, u8, &str); 13] = [
    (65, 1, "RX_LOS implemented"),
    (65, 2, "RX_LOS implemented, inverted"),
    (65, 3, "TX_FAULT implemented"),
    (65, 4, "TX_DISABLE implemented"),
    (65, 5, "RATE_SELECT implemented"),
    (65, 6, "Tunable transmitter technology"),
    (65, 7, "Receiver decision threshold implemented"),
    (64, 0, "Linear receiver output implemented"),
    (64, 1, "Power level 2 requirement"),
    (64, 2, "Cooled transceiver implemented"),
    (64, 3, "Retimer or CDR implemented"),
    (64, 4, "Paging implemented"),
    (64, 5, "Power level 3 requirement"),
];
fn encoding(code: u8) -> &'static str {
    const NAMES: [&str; 9] = [
        "unspecified",
        "8B/10B",
        "4B/5B",
        "NRZ",
        "Manchester",
        "SONET Scrambled",
        "64B/66B",
        "256B/257B (transcoded FEC-enabled data)",
        "PAM4",
    ];
    NAMES.get(code as usize).copied().unwrap_or(UNKNOWN)
}
fn rate(code: u8) -> &'static str {
    const NAMES: [&str; 5] = [
        "unspecified",
        "4/2/1G Rate_Select & AS0/AS1",
        "8/4/2G Rx Rate_Select only",
        "8/4/2G Independent Rx & Tx Rate_Select",
        "8/4/2G Tx Rate_Select only",
    ];
    NAMES.get(code as usize).copied().unwrap_or(UNKNOWN)
}
/// The extended codes as this family has them: the ones for one lane, or for
/// one of four.
fn wider(code: u8) -> Option<String> {
    let name = match code {
        0x03 => "100G Base-LR4 or 25GBase-LR",
        0x04 => "100G Base-ER4 or 25GBase-ER",
        0x16 => "10Gbase-T with SFI electrical interface",
        0x1c => "10Gbase-T Short Reach",
        c => extended(c)?,
    };
    Some(format!("Extended: {name}"))
}
/// Lines that may stand more than once: one string in --json, or a list.
pub fn list(s: &mut Sheet, label: &str, names: &[String]) {
    for name in names {
        s.line(label, name)
    }
    match names {
        [] => (),
        [one] => s.json.put(crate::module::key(label), &one[..]),
        many => s.json.put(
            crate::module::key(label),
            Json::from_iter(many.iter().map(|n| &n[..])),
        ),
    }
}
pub fn read(tool: &mut Tool, a: &[u8; 128], s: &mut Sheet) -> Result<()> {
    let bit = |byte: usize, bit: u8| a[byte] >> bit & 1 != 0;
    s.code("Identifier", a[0], crate::module::identifier(a[0]));
    s.code(
        "Extended identifier",
        a[1],
        "GBIC/SFP defined by 2-wire interface ID",
    );
    s.code("Connector", a[2], connector(a[2]));
    let mut codes = a[3..11].to_vec();
    codes.push(a[36]);
    s.bytes("Transceiver codes", &codes);
    let mut types: Vec<_> = TYPES
        .iter()
        .filter(|t| bit(t.0, t.1))
        .map(|t| t.2.to_string())
        .collect();
    types.extend(wider(a[36]));
    list(s, "Transceiver type", &types);
    s.code("Encoding", a[11], encoding(a[11]));
    // A rate above 25.4 GBd is given in units of 250 MBd, with its margin.
    let (rate_, high, low) = match a[12] {
        0xff => (250 * u32::from(a[66]), a[67], a[67]),
        0 => (0, 0, 0),
        n => (100 * u32::from(n), a[66], a[67]),
    };
    s.amount("BR Nominal", rate_, "MBd");
    s.code("Rate identifier", a[13], rate(a[13]));
    s.amount("Length (SMF)", a[14].into(), "km");
    s.amount("Length (OM2)", 10 * u32::from(a[16]), "m");
    s.amount("Length (OM1)", 10 * u32::from(a[17]), "m");
    s.amount("Length (Copper or Active cable)", a[18].into(), "m");
    s.amount("Length (OM3)", 10 * u32::from(a[19]), "m");
    if a[8] & (PASSIVE | ACTIVE) != 0 {
        let (label, words) = if a[8] & PASSIVE != 0 {
            let words = match a[60] {
                0 => "unspecified",
                1 => "SFF-8431 appendix E",
                _ => "unknown",
            };
            ("Passive Cu cmplnce.", words)
        } else {
            let words = match a[60] {
                0 => "unspecified",
                1 => "SFF-8431 appendix E",
                4 => "SFF-8431 limiting",
                _ => "unknown",
            };
            ("Active Cu cmplnce.", words)
        };
        s.code(label, a[60], &format!("{words} [SFF-8472 rev10.4 only]"))
    } else {
        s.amount("Laser wavelength", short(a, 60).into(), "nm")
    }
    s.letters("Vendor name", &a[20..36]);
    s.vendor(&a[37..40]);
    s.letters("Vendor PN", &a[40..56]);
    s.letters("Vendor rev", &a[56..60]);
    s.bytes("Option values", &a[64..66]);
    let options: Vec<_> = OPTIONS
        .iter()
        .filter(|o| bit(o.0, o.1))
        .map(|o| o.2.to_string())
        .collect();
    list(s, "Option", &options);
    s.amount("BR margin max", high.into(), "%");
    s.amount("BR margin min", low.into(), "%");
    s.letters("Vendor SN", &a[68..84]);
    s.letters("Date code", &a[84..92]);
    if a[92] & MEASURES != 0 {
        let place = Place {
            address: SECOND,
            ..Place::LOWER
        };
        measures(a, &half(tool, place, "Failed to read Page A2h.\n")?, s)
    }
    Ok(())
}
/// The second address: what is measured, the alarms, and their limits.
fn measures(a: &[u8; 128], b: &[u8; 128], s: &mut Sheet) {
    let external = a[92] & EXTERNAL != 0;
    let float = |at: usize| f32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as f64;
    // Section 9.3: what the host has to apply where the module has not.
    let linear = |raw: f64, at: usize| {
        if external {
            // The result is a whole number of units, as it is in the module.
            (f64::from(short(b, at)) * raw / 256.0).trunc() + f64::from(short(b, at + 2) as i16)
        } else {
            raw
        }
    };
    let warm = |at: usize| linear(f64::from(short(b, at) as i16), 84) / 256.0;
    let volt = |at: usize| linear(short(b, at).into(), 88) / 10000.0;
    let bias = |at: usize| linear(short(b, at).into(), 76).max(0.0) / 500.0;
    let sent = |at: usize| linear(short(b, at).into(), 80).max(0.0) / 10000.0;
    let received = |at: usize| {
        let raw = f64::from(short(b, at));
        let value = if external {
            // Five terms, the one of the fourth power first.
            (0..5).fold(0.0, |sum, i| sum * raw + float(56 + 4 * i)).floor().max(0.0)
        } else {
            raw
        };
        value / 10000.0
    };
    s.yes_no("Optical diagnostics support", true);
    let average = a[92] & AVERAGE != 0;
    let kind = if average {
        "Receiver signal average optical power"
    } else {
        "Receiver signal OMA"
    };
    s.line("Laser bias current", current(bias(100)));
    s.json.put("laser_tx_bias_current", Json::Array(vec![crate::module::measure(bias(100))]));
    s.line("Laser output power", light(sent(102)));
    s.json.put("transmit_avg_optical_power", Json::Array(vec![crate::module::measure(sent(102))]));
    s.line(kind, light(received(104)));
    s.put_received(kind, &[received(104)]);
    s.measured("Module temperature", warm(96), warmth);
    s.measured("Module voltage", volt(98), volts);
    let alarms = a[93] & ALARMS != 0;
    s.yes_no("Alarm/warning flags implemented", alarms);
    // The limits are kept with the alarms.
    if !alarms {
        return;
    }
    {
        // The bytes for alarms and for warnings, and in each the bit for the
        // high one; the low one is below it.
        for (label, byte, bit) in [
            ("Laser bias current", 0, 3),
            ("Laser output power", 0, 1),
            ("Module temperature", 0, 7),
            ("Module voltage", 0, 5),
            ("Laser rx power", 1, 7),
        ] {
            for (i, level) in LEVELS.iter().enumerate() {
                let from = [112, 116][i / 2] + byte;
                let on = b[from] >> (bit - i % 2) & 1 != 0;
                s.on_off(&format!("{label} {level}"), on)
            }
        }
    }
    let four = |at: usize, of: &dyn Fn(usize) -> f64| [0, 2, 4, 6].map(|i| of(at + i));
    s.limits("Laser bias current", four(16, &bias), current);
    s.limits("Laser output power", four(24, &sent), light);
    s.limits("Module temperature", four(0, &warm), warmth);
    s.limits("Module voltage", four(8, &volt), volts);
    s.limits("Laser rx power", four(32, &received), light);
}
