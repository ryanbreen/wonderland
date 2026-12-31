//! What -s and -d choose. A field left out or given as * matches anything,
//! and a later option replaces only the fields that it names.
use crate::read::Function;

#[derive(Default)]
pub struct Select {
    domain: Option<u32>,
    bus: Option<u32>,
    slot: Option<u32>,
    function: Option<u32>,
    vendor: Option<u32>,
    device: Option<u32>,
    /// The digits of the class that count, and their value.
    class: Option<(u32, u32)>,
    interface: Option<u32>,
}

fn hex(field: &str, most: u32) -> Option<u32> {
    let digits = field
        .strip_prefix("0x")
        .or_else(|| field.strip_prefix("0X"))
        .unwrap_or(field);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().filter(|&n| n <= most)
}

fn set(place: &mut Option<u32>, field: &str, most: u32, what: &str) -> Result<(), String> {
    if !matches!(field, "" | "*") {
        *place = Some(hex(field, most).ok_or_else(|| format!("Invalid {what}"))?);
    }
    Ok(())
}

impl Select {
    /// The domain that a scan of the buses is in.
    pub fn domain(&self) -> u32 {
        self.domain.unwrap_or(0)
    }

    /// Whether the address is a chosen one, whatever is there.
    pub fn reaches(&self, f: &Function) -> bool {
        let is = |want: Option<u32>, have: u8| want.is_none_or(|want| want == have.into());
        self.domain.is_none_or(|want| want == f.domain)
            && is(self.bus, f.bus)
            && is(self.slot, f.slot)
            && is(self.function, f.function)
    }

    pub fn slot(&mut self, text: &str) -> Result<(), String> {
        let mut fields = text.rsplit(':');
        let last = fields.next().unwrap_or("");
        let (bus, domain) = (fields.next(), fields.next());
        if fields.next().is_some() {
            return Err("Too many fields".into());
        }
        let (slot, function) = last.split_once('.').unwrap_or((last, ""));
        set(
            &mut self.domain,
            domain.unwrap_or(""),
            u32::MAX,
            "domain number",
        )?;
        set(&mut self.bus, bus.unwrap_or(""), 0xff, "bus number")?;
        set(&mut self.slot, slot, 0x1f, "slot number")?;
        set(&mut self.function, function, 7, "function number")
    }

    pub fn codes(&mut self, text: &str) -> Result<(), String> {
        let fields: Vec<_> = text.split(':').collect();
        let (vendor, device) = match fields[..] {
            [_] => return Err("At least two fields must be given".into()),
            [vendor, device, ..] if fields.len() <= 4 => (vendor, device),
            _ => return Err("Too many fields".into()),
        };
        set(&mut self.vendor, vendor, 0xffff, "vendor ID")?;
        set(&mut self.device, device, 0xffff, "device ID")?;
        if let Some(class) = fields.get(2).filter(|f| !matches!(**f, "" | "*")) {
            self.class = Some(class_digits(class).ok_or("Invalid class code")?);
        }
        let interface = fields.get(3).copied().unwrap_or("");
        set(
            &mut self.interface,
            interface,
            0xff,
            "programming interface code",
        )
    }

    pub fn takes(&self, f: &Function) -> bool {
        let is = |want: Option<u32>, have: u32| want.is_none_or(|want| want == have);
        let class = u32::from(f.word(10));
        self.reaches(f)
            && is(self.vendor, f.word(0).into())
            && is(self.device, f.word(2).into())
            && is(self.interface, f.raw[9].into())
            && self.class.is_none_or(|(mask, want)| class & mask == want)
    }
}

/// Up to four digits, where an x stands for any one of them.
fn class_digits(text: &str) -> Option<(u32, u32)> {
    let text = text.strip_prefix("0x").unwrap_or(text);
    if text.is_empty() || text.len() > 4 {
        return None;
    }
    let (mut mask, mut value) = (0xffff, 0);
    for digit in text.chars() {
        mask <<= 4;
        value <<= 4;
        if !matches!(digit, 'x' | 'X') {
            mask |= 15;
            value |= digit.to_digit(16)?;
        }
    }
    Some((mask & 0xffff, value))
}
