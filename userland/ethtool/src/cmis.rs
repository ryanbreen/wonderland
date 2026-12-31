//! Modules of eight lanes and more, and newer ones of fewer: CMIS.
use crate::json::Object;
use crate::kernel::Tool;
use crate::module::{
    connector, current, half, key, light, short, technology, volts, warmth, yes, Place, Sheet,
    COPPER, LEVELS, UNKNOWN,
};
use crate::qsfp::four;
use bu_netcfg::Result;

/// Byte 2: the module has no pages but the first.
const FLAT: u8 = 1 << 7;
/// The state of a module that reports a fault.
const FAULT: u8 = 5;
/// Lanes of one bank.
const LANES: usize = 8;

/// A version: the parts, before and after the point.
fn version(s: &mut Sheet, label: &str, start: &str, parts: (u8, u8)) {
    s.line(label, format_args!("{start}{}.{}", parts.0, parts.1));
    let mut o = Object::new();
    o.put("major", parts.0);
    o.put("minor", parts.1);
    s.json.put(key(label), o)
}
/// A flag of each lane, on one line.
pub fn flags(s: &mut Sheet, label: &str, lanes: Vec<bool>) {
    let list: Vec<_> = lanes.iter().map(|on| yes(*on)).collect();
    let text = if lanes.contains(&true) {
        format!("[ {} ]", list.join(", "))
    } else {
        "None".into()
    };
    s.put(label, text, crate::json::Json::from_iter(lanes))
}
/// The bit of each lane in a byte of each bank: the first lane has bit 0.
fn lanes(banks: &[[u8; 128]], byte: usize) -> Vec<bool> {
    let of = |b: &[u8; 128]| (0..LANES).map(|i| b[byte] >> i & 1 != 0).collect::<Vec<_>>();
    banks.iter().flat_map(of).collect()
}
fn state(code: u8) -> &'static str {
    match code {
        1 => "ModuleLowPwr",
        2 => "ModulePwrUp",
        3 => "ModuleReady",
        4 => "ModulePwrDn",
        5 => "ModuleFault",
        _ => UNKNOWN,
    }
}
fn fault(code: u8) -> &'static str {
    match code {
        0 => "No fault detected / not supported",
        1 => "TEC runaway",
        2 => "Data memory corrupted",
        3 => "Program memory corrupted",
        _ => UNKNOWN,
    }
}
fn metres(v: f64) -> String {
    format!("{v:.4}m")
}
fn kilometres(v: f64) -> String {
    format!("{v:.4}km")
}
fn nanometres(v: f64) -> String {
    format!("{v:.4}nm")
}
fn watts(v: f64) -> String {
    format!("{v:.4}W")
}
/// A length: a number in the lower six bits, and its unit in the others.
fn length(code: u8) -> f64 {
    f64::from(code & 63) * [1.0, 10.0, 100.0, 1000.0][code as usize >> 6] / 10.0
}
pub fn read(tool: &mut Tool, l: &[u8; 128], s: &mut Sheet) -> Result<()> {
    let u = &half(tool, Place::upper(0, 0), "")?;
    let mut more = None;
    if l[2] & FLAT == 0 {
        let about = half(tool, Place::upper(1, 0), "")?;
        let limits = half(tool, Place::upper(2, 0), "")?;
        // Byte 142 of the page: how many banks of lanes there are.
        let count = [1, 2, 4, 0][about[14] as usize & 3];
        let banks: Vec<_> = (0..count)
            .map(|bank| half(tool, Place::upper(0x11, bank), ""))
            .collect::<Result<_>>()?;
        more = Some((about, limits, banks))
    }
    let kind = l[0];
    s.code("Identifier", kind, crate::module::identifier(kind));
    s.amount("Power class", u32::from(u[72] >> 5) + 1, "");
    s.measured("Max power", f64::from(u[73]) / 4.0, watts);
    s.code("Connector", u[75], connector(u[75]));
    match u[74] {
        0xff => s.put("Cable assembly length", "> 6.3km", "> 6.3km"),
        code => s.measured("Cable assembly length", length(code), metres),
    }
    if let Some((about, ..)) = &more {
        for (i, whose) in ["Tx", "Rx"].iter().enumerate() {
            s.yes_no(&format!("{whose} CDR bypass control"), about[33 + i] & 2 != 0)
        }
        for (i, whose) in ["Tx", "Rx"].iter().enumerate() {
            s.yes_no(&format!("{whose} CDR"), about[33 + i] & 1 != 0)
        }
    }
    let how = u[84];
    s.code("Transmitter technology", how, technology(how));
    if (COPPER..16).contains(&how) {
        for (speed, loss) in ["5", "7", "12.9", "25.8"].iter().zip(&u[76..80]) {
            s.amount(&format!("Attenuation at {speed}GHz"), (*loss).into(), "db")
        }
    } else if let Some((about, ..)) = &more {
        s.measured("Laser wavelength", f64::from(short(about, 10)) / 20.0, nanometres);
        s.measured(
            "Laser wavelength tolerance",
            f64::from(short(about, 12)) / 200.0,
            nanometres,
        )
    }
    if let Some((about, ..)) = &more {
        s.measured("Length (SMF)", length(about[4]), kilometres);
        for (i, (label, unit)) in [("OM5", 2), ("OM4", 2), ("OM3", 2), ("OM2", 1)].iter().enumerate()
        {
            s.amount(&format!("Length ({label})"), unit * u32::from(about[5 + i]), "m")
        }
    }
    s.letters("Vendor name", &u[1..17]);
    s.vendor(&u[17..20]);
    s.letters("Vendor PN", &u[20..36]);
    s.letters("Vendor rev", &u[36..38]);
    s.letters("Vendor SN", &u[38..54]);
    s.letters("Date code", &u[54..62]);
    // Only some makers' modules have one.
    if u[62] != 0 && u[62..72].iter().any(|b| *b != b' ') {
        s.letters("CLEI code", &u[62..72])
    }
    version(s, "Revision compliance", "Rev. ", (l[1] >> 4, l[1] & 15));
    if let Some((about, _, banks)) = &more {
        // What each flag is, the byte and the bit that say whether it is
        // raised at all, and its byte in each bank.
        for (label, byte, bit, at) in [
            ("Rx loss of signal", 30, 1, 19),
            ("Tx loss of signal", 29, 1, 8),
            ("Rx loss of lock", 30, 2, 20),
            ("Tx loss of lock", 29, 2, 9),
            ("Tx fault", 29, 0, 7),
            ("Tx adaptive eq fault", 29, 3, 10),
        ] {
            if about[byte] >> bit & 1 != 0 {
                flags(s, label, lanes(banks, at))
            }
        }
    }
    let now = l[3] >> 1 & 7;
    s.code("Module state", now, state(now));
    if now == FAULT {
        s.code("Module Fault Cause", l[41], fault(l[41]))
    }
    for (label, name, bit) in [
        ("LowPwrAllowRequestHW", "low_pwr_allow_request_hw", 6),
        ("LowPwrRequestSW", "low_pwr_request_sw", 4),
    ] {
        let set = l[26] >> bit & 1 != 0;
        s.line(label, crate::module::on(set));
        s.json.put(name, set)
    }
    if let Some((about, limits, banks)) = &more {
        measures(l, about, limits, banks, s)
    }
    version(s, "Active firmware version", "", (l[39], l[40]));
    if let Some((about, ..)) = &more {
        version(s, "Inactive firmware version", "", (about[0], about[1]));
        messages(about, s)
    }
    Ok(())
}
/// What the module and each lane measure, the alarms, and their limits.
fn measures(l: &[u8; 128], about: &[u8; 128], t: &[u8; 128], banks: &[[u8; 128]], s: &mut Sheet) {
    // Currents are in units of 2 uA, or of twice or four times as much.
    let unit = [1.0, 2.0, 4.0, 1.0][about[32] as usize >> 3 & 3];
    let bias = |v: u16| unit * f64::from(v) / 500.0;
    let warm = |v: u16| f64::from(v as i16) / 256.0;
    let power = |v: u16| f64::from(v) / 10000.0;
    s.measured("Module temperature", warm(short(l, 14)), warmth);
    s.measured("Module voltage", power(short(l, 16)), volts);
    let each = |at: usize, of: &dyn Fn(u16) -> f64| {
        let of = |b: &[u8; 128]| (0..LANES).map(|i| of(short(b, at + 2 * i))).collect::<Vec<_>>();
        banks.iter().flat_map(of).collect::<Vec<_>>()
    };
    let has = |bit: u8| about[32] >> bit & 1 != 0 && !banks.is_empty();
    if has(0) {
        s.lanes("Laser tx bias current", &each(42, &bias), current)
    }
    if has(1) {
        s.lanes("Transmit avg optical power", &each(26, &power), light)
    }
    if has(2) {
        s.received(about[23] & 1 << 4 != 0, &each(58, &power))
    }
    for (label, first) in [("Module temperature", 0), ("Module voltage", 4)] {
        for (i, level) in LEVELS.iter().enumerate() {
            s.on_off(&format!("{label} {level}"), l[9] >> (first + i) & 1 != 0)
        }
    }
    for (label, byte, bit) in [
        ("Laser bias current", 15, 0),
        ("Laser tx power", 11, 1),
        ("Laser rx power", 21, 2),
    ] {
        for (i, level) in LEVELS.iter().enumerate() {
            if has(bit) {
                s.alarms(&format!("{label} {level}"), &lanes(banks, byte + i))
            }
        }
    }
    s.limits("Laser bias current", four(t, 56, bias), current);
    s.limits("Laser output power", four(t, 48, power), light);
    s.limits("Module temperature", four(t, 0, warm), warmth);
    s.limits("Module voltage", four(t, 8, power), volts);
    s.limits("Laser rx power", four(t, 64, power), light)
}
/// The module's command block: whether it takes messages, and how.
fn messages(about: &[u8; 128], s: &mut Sheet) {
    let instances = about[35] >> 6;
    if !matches!(instances, 1 | 2) {
        return;
    }
    s.amount("CDB instances", instances.into(), "");
    let words = |on: bool, yes: &'static str, no: &'static str| if on { yes } else { no };
    let mode = words(about[35] & 1 << 5 != 0, "Supported", "Not supported");
    s.put("CDB background mode", mode, mode);
    s.amount("CDB EPL pages", (about[35] & 15).into(), "");
    let most = 8 * (u32::from(about[36]) + 1);
    s.amount("CDB Maximum EPL RW length", most, "");
    s.amount("CDB Maximum LPL RW length", most.min(128), "");
    let how = words(about[37] & 1 << 7 != 0, "Single write", "Multiple writes");
    s.put("CDB trigger method", how, how)
}
