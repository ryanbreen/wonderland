//! -m: the pages of a module's memory. What they say is told by the readers
//! for each family of modules, by their published texts: SFF-8472, SFF-8636,
//! and CMIS, with the codes of SFF-8024.
use crate::device::run;
use crate::eeprom::dump;
use crate::json::{Json, Object};
use crate::kernel::{cmd, put_u8, Ask, Tool};
use crate::old::{at, call, record};
use crate::words::{number_to, Reader, Words};
use crate::{cmis, qsfp, sfp};
use bu_netcfg::{refuse, Result};
use std::fmt::Display;

/// Half of what a module shows at a time: a page is the upper half of 256
/// bytes, and the lower half is always the same.
pub const PAGE: usize = 128;
/// The addresses on the module's own bus.
pub const FIRST: u8 = 0x50;
pub const SECOND: u8 = 0x51;

/// A place in a module's memory.
#[derive(Clone, Copy)]
pub struct Place {
    pub offset: u32,
    pub length: u32,
    pub page: u8,
    pub bank: u8,
    pub address: u8,
}
impl Place {
    /// The lower half of what is always there.
    pub const LOWER: Self = Self {
        offset: 0,
        length: PAGE as u32,
        page: 0,
        bank: 0,
        address: FIRST,
    };
    pub fn upper(page: u8, bank: u8) -> Self {
        Self {
            offset: PAGE as u32,
            page,
            bank,
            ..Self::LOWER
        }
    }
}
fn ask(tool: &mut Tool, p: Place) -> Result<std::result::Result<Vec<u8>, Vec<u8>>> {
    let ask = Ask::new(cmd::MODULE_EEPROM).with(|r| {
        r.u32(3, p.length).u32(2, p.offset);
        put_u8(r, 4, p.page);
        put_u8(r, 5, p.bank);
        put_u8(r, 6, p.address)
    });
    match tool.ask(ask)? {
        Ok(list) => {
            let mut data = vec![];
            for reply in &list {
                data.extend(reply.attrs()?.get(7).unwrap_or_default())
            }
            Ok(Ok(data))
        }
        Err(e) => Ok(Err(tool.reason(cmd::MODULE_EEPROM, &e)?)),
    }
}
/// Read a half that a decoder needs. `what` words that it could not be read.
pub fn half(tool: &mut Tool, p: Place, what: &str) -> Result<[u8; PAGE]> {
    let data = ask(tool, p)?.map_err(|mut why| {
        why.extend(what.bytes());
        refuse(why, 1)
    })?;
    let data = data.get(..PAGE).and_then(|d| d.try_into().ok());
    data.ok_or_else(|| refuse(format!("The kernel gave a part of a module's page\n{what}"), 1))
}
/// -m.
pub fn show(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let (mut hex, mut raw) = (false, false);
    let (mut offset, mut length, mut page, mut bank) = (None, None, None, None);
    let mut address = FIRST;
    while let Some(name) = reader.next()? {
        match name {
            b"hex" => hex = reader.on_off()?,
            b"raw" => raw = reader.on_off()?,
            b"offset" => offset = Some(reader.u32()?),
            b"length" => length = Some(reader.u32()?),
            b"page" => page = Some(reader.u8()?),
            b"bank" => bank = Some(reader.u8()?),
            b"i2c" => address = reader.read(|w| number_to(w, 127))? as u8,
            _ => return Err(reader.unknown()),
        }
    }
    if hex && raw {
        return Err(refuse("Hex and raw dump cannot be specified together\n", 1));
    }
    let one = page.is_some() || bank.is_some() || (!hex && !raw && offset.or(length).is_some());
    if hex || raw || one {
        let (start, data) = if one {
            let page = page.unwrap_or(0);
            // Pages above the first have only an upper half.
            let start = if page == 0 { 0 } else { PAGE as u32 };
            let p = Place {
                offset: offset.unwrap_or(start),
                length: length.filter(|n| *n > 0).unwrap_or(PAGE as u32),
                page,
                bank: bank.unwrap_or(0),
                address,
            };
            (p.offset, ask(tool, p)?.map_err(|why| refuse(why, 1))?)
        } else {
            whole(tool, offset.unwrap_or(0), length)?
        };
        return if raw {
            tool.out.write_all(&data)
        } else {
            tool.out.write_all(dump(start, &data).as_bytes())
        };
    }
    let first = Place {
        length: 1,
        ..Place::LOWER
    };
    let kind = ask(tool, first)?.map_err(|why| refuse(why, 1))?;
    let lower = half(tool, Place::LOWER, "")?;
    let mut sheet = Sheet::new();
    let done = match kind.first().copied().unwrap_or(0) {
        3 if lower[1] == sfp::BY_SERIAL => sfp::read(tool, &lower, &mut sheet),
        0x0c | 0x0d | 0x11 => qsfp::read(tool, &lower, &mut sheet),
        0x18 | 0x19 | 0x1b | 0x1e..=0x20 => cmis::read(tool, &lower, &mut sheet),
        // Modules that are known by name alone.
        id @ 1..=3 => {
            sheet.code("Identifier", id, identifier(id));
            Ok(())
        }
        _ => return tool.out.write_all(dump(0, &lower).as_bytes()),
    };
    // What was read before a page that could not be is still shown.
    if tool.json && !sheet.text.is_empty() {
        tool.emit(sheet.json)
    } else {
        tool.out.write_all(sheet.text.as_bytes())?
    }
    done
}
/// The memory as the older calls have it: one half after another.
fn whole(tool: &mut Tool, start: u32, length: Option<u32>) -> Result<(u32, Vec<u8>)> {
    const WHAT: &str = "Cannot get module EEPROM information";
    let mut info = record(&[call::MODULE_INFO], 44);
    run(tool, &mut info, WHAT, 1)?;
    let size = at(&info, 8).min(1 << 20);
    let length = length.unwrap_or(size.saturating_sub(start));
    if start.checked_add(length).is_none_or(|end| end > size) {
        return Err(refuse(
            format!("The module's memory has {size} bytes, and none beyond\n"),
            1,
        ));
    }
    let mut data = record(
        &[call::MODULE_EEPROM, 0, start, length],
        16 + length as usize,
    );
    run(tool, &mut data, "Cannot get Module EEPROM data", 1)?;
    Ok((start, data.split_off(16)))
}

/// What a module's pages say, as text and as JSON.
pub struct Sheet {
    pub text: String,
    pub json: Object,
}
/// The key of --json for a label.
pub fn key(label: &str) -> String {
    label.to_ascii_lowercase().replace(' ', "_")
}
/// A measure in --json: up to six digits that count.
pub fn measure(v: f64) -> Json {
    if v == 0.0 || !v.is_finite() {
        return Json::Num(0);
    }
    let before = v.abs().log10().floor() as i32 + 1;
    let text = format!("{:.*}", (6 - before).clamp(0, 10) as usize, v);
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.'),
        false => &text,
    };
    Json::Raw(text.into())
}
pub fn yes(on: bool) -> &'static str {
    if on {
        "Yes"
    } else {
        "No"
    }
}
pub fn on(on: bool) -> &'static str {
    if on {
        "On"
    } else {
        "Off"
    }
}
/// Light, from units of 0.1 uW.
pub fn light(mw: f64) -> String {
    format!("{mw:.4} mW / {:.2} dBm", 10.0 * mw.log10())
}
pub fn warmth(c: f64) -> String {
    format!("{c:.2} degrees C / {:.2} degrees F", c * 1.8 + 32.0)
}
pub fn current(ma: f64) -> String {
    format!("{ma:.3} mA")
}
pub fn volts(v: f64) -> String {
    format!("{v:.4} V")
}
/// Two bytes, the higher first.
pub fn short(page: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([page[at], page[at + 1]])
}
impl Sheet {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            json: Object::new(),
        }
    }
    pub fn line(&mut self, label: &str, value: impl Display) {
        self.text.push_str(&format!("\t{label:<41} : {value}\n"))
    }
    pub fn put(&mut self, label: &str, value: impl Display, json: impl Into<Json>) {
        self.line(label, value);
        self.json.put(key(label), json)
    }
    /// A code, with the words for it.
    pub fn code(&mut self, label: &str, code: u8, words: &str) {
        self.line(label, format_args!("0x{code:02x} ({words})"));
        self.json.put(key(label), code);
        self.json.put(key(label) + "_description", words)
    }
    /// A number with a unit.
    pub fn amount(&mut self, label: &str, n: u32, unit: &str) {
        self.put(label, format_args!("{n}{unit}"), n)
    }
    pub fn measured(&mut self, label: &str, v: f64, how: fn(f64) -> String) {
        self.put(label, how(v), measure(v))
    }
    pub fn yes_no(&mut self, label: &str, v: bool) {
        self.put(label, yes(v), v)
    }
    pub fn on_off(&mut self, label: &str, v: bool) {
        self.put(label, on(v), v)
    }
    /// Letters, padded with spaces. What cannot be printed is shown as `_`.
    pub fn letters(&mut self, label: &str, field: &[u8]) {
        let text: String = field
            .iter()
            .map(|b| if (32..127).contains(b) { *b as char } else { '_' })
            .collect();
        let text = text.trim_end_matches(' ');
        self.put(label, text, text)
    }
    pub fn vendor(&mut self, oui: &[u8]) {
        let hex: Vec<_> = oui.iter().map(|b| format!("{b:02x}")).collect();
        self.put("Vendor OUI", hex.join(":"), Json::from_iter(oui.iter().copied()))
    }
    /// Bytes as they are.
    pub fn bytes(&mut self, label: &str, bytes: &[u8]) {
        let hex: Vec<_> = bytes.iter().map(|b| format!("0x{b:02x}")).collect();
        self.put(label, hex.join(" "), Json::from_iter(bytes.iter().copied()))
    }
    /// A measure of each lane.
    pub fn lanes(&mut self, label: &str, values: &[f64], how: fn(f64) -> String) {
        for (i, v) in values.iter().enumerate() {
            self.line(&format!("{label} (Channel {})", i + 1), how(*v))
        }
        self.json.put(key(label), values.iter().map(|v| measure(*v)).collect::<Json>())
    }
    /// The light that each lane receives: as an average or as a swing.
    pub fn received(&mut self, average: bool, values: &[f64]) {
        let kind = if average {
            "Rcvr signal avg optical power"
        } else {
            "Receiver signal OMA"
        };
        for (i, v) in values.iter().enumerate() {
            self.line(&format!("{kind} (Channel {})", i + 1), light(*v))
        }
        self.put_received(kind, values)
    }
    pub fn put_received(&mut self, kind: &str, values: &[f64]) {
        let mut o = Object::new();
        o.put("values", values.iter().map(|v| measure(*v)).collect::<Json>());
        o.put("type", kind);
        self.json.put("rx_power", o)
    }
    /// An alarm of each lane.
    pub fn alarms(&mut self, label: &str, lanes: &[bool]) {
        for (i, v) in lanes.iter().enumerate() {
            self.line(&format!("{label} (Chan {})", i + 1), on(*v))
        }
        self.json.put(key(label), Json::from_iter(lanes.iter().copied()))
    }
    /// The limits of a measure, in the order that every family has them.
    pub fn limits(&mut self, label: &str, values: [f64; 4], how: fn(f64) -> String) {
        let mut o = Object::new();
        for (level, v) in LEVELS.iter().zip(values) {
            self.line(&format!("{label} {level} threshold"), how(v));
            o.put(key(level) + "_threshold", measure(v))
        }
        self.json.put(key(label), o)
    }
}
pub const LEVELS: [&str; 4] = ["high alarm", "low alarm", "high warning", "low warning"];

/// SFF-8024, table 4-1.
pub fn identifier(id: u8) -> &'static str {
    match id {
        1 => "GBIC",
        2 => "module soldered to motherboard",
        3 => "SFP",
        0x0c => "QSFP",
        0x0d => "QSFP+",
        0x11 => "QSFP28",
        0x18 => "QSFP-DD Double Density 8X Pluggable Transceiver (INF-8628)",
        0x19 => "OSFP 8X Pluggable Transceiver",
        0x1b => "DSFP Dual Small Form Factor Pluggable Transceiver",
        0x1e => "QSFP+ or later with Common Management Interface Specification (CMIS)",
        0x1f => {
            "SFP-DD Double Density 2X Pluggable Transceiver with Common Management Interface Specification (CMIS)"
        }
        0x20 => "SFP+ and later with Common Management Interface Specification (CMIS)",
        _ => UNKNOWN,
    }
}
pub const UNKNOWN: &str = "reserved or unknown";
/// SFF-8024, table 4-3.
pub fn connector(code: u8) -> &'static str {
    const FIRST: [&str; 14] = [
        "unknown or unspecified",
        "SC",
        "Fibre Channel Style 1 copper",
        "Fibre Channel Style 2 copper",
        "BNC/TNC",
        "Fibre Channel coaxial headers",
        "FibreJack",
        "LC",
        "MT-RJ",
        "MU",
        "SG",
        "Optical pigtail",
        "MPO Parallel Optic",
        "MPO Parallel Optic - 2x16",
    ];
    const LATER: [&str; 9] = [
        "HSSDC II",
        "Copper pigtail",
        "RJ45",
        "No separable connector",
        "MXC 2x16",
        "CS optical connector",
        "Mini CS optical connector",
        "MPO 2x12",
        "MPO 1x16",
    ];
    let later = |i: u8| LATER.get(i as usize);
    let name = FIRST.get(code as usize);
    name.or_else(|| later(code.checked_sub(0x20)?)).copied().unwrap_or(UNKNOWN)
}
/// SFF-8024, table 4-4: the extended codes of what a module is for. A family
/// words some of them in its own way.
pub fn extended(code: u8) -> Option<&'static str> {
    Some(match code {
        0x01 => "100G AOC or 25GAUI C2M AOC with worst BER of 5x10^(-5)",
        0x02 => "100G Base-SR4 or 25GBase-SR",
        0x08 => "100G ACC or 25GAUI C2M ACC with worst BER of 5x10^(-5)",
        0x0b => "100G Base-CR4 or 25G Base-CR CA-L",
        0x0c => "25G Base-CR CA-S",
        0x0d => "25G Base-CR CA-N",
        0x18 => "100G AOC or 25GAUI C2M AOC with worst BER of 10^(-12)",
        0x19 => "100G ACC or 25GAUI C2M ACC with worst BER of 10^(-12)",
        0x1a => {
            "100GE-DWDM2 (DWDM transceiver using 2 wavelengths on a 1550 nm DWDM grid with a reach up to 80 km)"
        }
        0x1b => "100G 1550nm WDM (4 wavelengths)",
        0x1d => "5GBASE-T",
        0x1e => "2.5GBASE-T",
        0x1f => "40G SWDM4",
        0x20 => "100G SWDM4",
        0x21 => "100G PAM4 BiDi",
        0x22 => "4WDM-10 MSA (10km version of 100G CWDM4 with same RS(528,514) FEC in host system)",
        0x23 => "4WDM-20 MSA (20km version of 100GBASE-LR4 with RS(528,514) FEC in host system)",
        0x24 => "4WDM-40 MSA (40km reach with APD receiver and RS(528,514) FEC in host system)",
        0x25 => "100GBASE-DR (clause 140), CAUI-4 (no FEC)",
        0x26 => "100G-FR or 100GBASE-FR1 (clause 140), CAUI-4 (no FEC)",
        0x27 => "100G-LR or 100GBASE-LR1 (clause 140), CAUI-4 (no FEC)",
        0x30 => {
            "Active Copper Cable with 50GAUI, 100GAUI-2 or 200GAUI-4 C2M. Providing a worst BER of 10-6 or below"
        }
        0x31 => {
            "Active Optical Cable with 50GAUI, 100GAUI-2 or 200GAUI-4 C2M. Providing a worst BER of 10-6 or below"
        }
        0x32 => {
            "Active Copper Cable with 50GAUI, 100GAUI-2 or 200GAUI-4 C2M. Providing a worst BER of 2.6x10-4 for ACC, 10-5 for AUI, or below"
        }
        0x33 => {
            "Active Optical Cable with 50GAUI, 100GAUI-2 or 200GAUI-4 C2M. Providing a worst BER of 2.6x10-4 for ACC, 10-5 for AUI, or below"
        }
        0x40 => "50GBASE-CR, 100GBASE-CR2, or 200GBASE-CR4",
        0x41 => "50GBASE-SR, 100GBASE-SR2, or 200GBASE-SR4",
        0x42 => "50GBASE-FR or 200GBASE-DR4",
        0x43 => "200GBASE-FR4",
        0x44 => "200G 1550 nm PSM4",
        0x45 => "50GBASE-LR",
        0x46 => "200GBASE-LR4",
        0x50 => "64GFC EA",
        0x51 => "64GFC SW",
        0x52 => "64GFC LW",
        0x53 => "128GFC EA",
        0x54 => "128GFC SW",
        0x55 => "128GFC LW",
        _ => return None,
    })
}
/// How a lane's light is made, which SFF-8636 and CMIS number alike.
pub fn technology(code: u8) -> &'static str {
    match code {
        0 => "850 nm VCSEL",
        1 => "1310 nm VCSEL",
        2 => "1550 nm VCSEL",
        3 => "1310 nm FP",
        4 => "1310 nm DFB",
        5 => "1550 nm DFB",
        6 => "1310 nm EML",
        7 => "1550 nm EML",
        8 => "Others/Undefined",
        9 => "1490 nm DFB",
        10 => "Copper cable, unequalized",
        11 => "Copper cable, passive equalized",
        12 => "Copper cable, near and far end limiting active equalizers",
        13 => "Copper cable, far end limiting active equalizers",
        14 => "Copper cable, near end limiting active equalizers",
        15 => "Copper cable, linear active equalizers",
        _ => UNKNOWN,
    }
}
/// The first technology that is a copper cable.
pub const COPPER: u8 = 10;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_have_six_digits() {
        for (v, text) in [(0.0, "0"), (-5.0, "-5"), (3.3, "3.3"), (0.0001, "0.0001")] {
            let mut out = vec![];
            measure(v).print(&mut out, 0);
            assert_eq!(out, text.as_bytes());
        }
        assert_eq!(measure(2948.40004), Json::Raw("2948.4".into()));
        assert_eq!(measure(123456.7), Json::Raw("123457".into()));
    }
}
