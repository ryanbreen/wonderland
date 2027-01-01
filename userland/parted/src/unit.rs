//! Places on a disk as a user writes and reads them: in sectors, bytes, multiples of 1000 or
//! 1024 bytes, percent, cylinders, or as cylinder, head, and sector.

/// The size of a disk, and the cylinders that it is said to have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// The bytes of a sector.
    pub sector: u64,
    pub sectors: u64,
    pub heads: u64,
    /// The sectors of a track.
    pub track: u64,
}

impl Shape {
    pub fn bytes(&self) -> u64 {
        self.sector * self.sectors
    }
    /// The sectors of a cylinder.
    pub fn cylinder(&self) -> u64 {
        self.heads * self.track
    }
    pub fn cylinders(&self) -> u64 {
        self.sectors / self.cylinder()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    /// The unit that shows a number in few digits. A number without a unit is in MB then.
    Compact,
    Sector,
    Byte,
    Cylinder,
    Chs,
    Percent,
    /// This many bytes.
    Bytes(u64),
}

const TERA: u64 = 1_000_000_000_000;

/// The units with their names, in the order in which the start of a name finds one.
pub const UNITS: [(&str, Unit); 14] = [
    ("s", Unit::Sector),
    ("B", Unit::Byte),
    ("kB", Unit::Bytes(1000)),
    ("MB", Unit::Bytes(1_000_000)),
    ("GB", Unit::Bytes(1_000_000_000)),
    ("TB", Unit::Bytes(TERA)),
    ("compact", Unit::Compact),
    ("cyl", Unit::Cylinder),
    ("chs", Unit::Chs),
    ("%", Unit::Percent),
    ("kiB", Unit::Bytes(1 << 10)),
    ("MiB", Unit::Bytes(1 << 20)),
    ("GiB", Unit::Bytes(1 << 30)),
    ("TiB", Unit::Bytes(1 << 40)),
];

impl Unit {
    pub fn name(self) -> &'static str {
        let found = UNITS.iter().find(|(_, unit)| *unit == self);
        found.map_or("", |(name, _)| name)
    }
    /// Whether the numbers of a disk are its cylinders.
    pub fn is_old(self) -> bool {
        matches!(self, Self::Cylinder | Self::Chs)
    }
    /// The unit after a number: a name, the start of one, or a name with more behind it.
    fn after(text: &str) -> Option<Self> {
        let starts = |long: &str, short: &str| {
            let start = long.as_bytes().get(..short.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(short.as_bytes()))
        };
        let fits = |&&(name, _): &&(&str, Unit)| starts(name, text) || starts(text, name);
        if text.is_empty() {
            return None;
        }
        // "MiB" is more of a name than "MB", but neither starts the other.
        UNITS.iter().find(fits).map(|(_, unit)| *unit)
    }
    fn size(self, shape: &Shape) -> u64 {
        match self {
            Self::Sector => shape.sector,
            Self::Byte => 1,
            Self::Compact | Self::Cylinder | Self::Chs => shape.cylinder() * shape.sector,
            Self::Percent => (shape.bytes() / 100).max(1),
            Self::Bytes(n) => n,
        }
    }
}

/// A place that a user wrote, in sectors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub at: u64,
    /// The first and the last sector that are meant as well, because the number is a rough one.
    pub range: [u64; 2],
    /// Whether what ends here leaves this sector to what comes next, as with 2MiB.
    pub open: bool,
}

impl Place {
    pub fn exact(at: u64) -> Self {
        Self { at, range: [at; 2], open: false }
    }
    /// The end of what begins at this sector.
    pub fn end_of(self, start: u64) -> Self {
        match self.open && self.at != start && self.at > 0 {
            true => Self::exact(self.at - 1),
            false => self,
        }
    }
}

/// Why a text is no place. The text is that of the message.
#[derive(Debug, PartialEq)]
pub enum Wrong {
    Number,
    Small,
    Outside,
    Text(String),
}

/// Read a place on a disk. `usual` is the unit of a number without one.
pub fn read(text: &str, usual: Unit, shape: &Shape) -> Result<Place, Wrong> {
    let text = text.trim();
    let whole = text.strip_prefix('-');
    let body = whole.unwrap_or(text);
    let length = body.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.');
    let (number, suffix) = body.split_at(length.count());
    let punctuation = text.bytes().filter(u8::is_ascii_punctuation).count();
    // A minus and a decimal point make two as well, and a number such as 5.5% has them.
    let plain = suffix == "%" || suffix.bytes().all(|b| b.is_ascii_alphabetic());
    if punctuation == 2 && !(plain && number.parse::<f64>().is_ok()) {
        return read_chs(text, shape);
    }
    let (digits, fraction) = number.split_once('.').unwrap_or((number, ""));
    if digits.is_empty() {
        return Err(Wrong::Number);
    }
    let fraction: String = fraction.chars().take_while(char::is_ascii_digit).collect();
    let value: f64 = format!("{digits}.{fraction}0").parse().map_err(|_| Wrong::Number)?;
    if value < 1.0 && fraction.bytes().any(|b| b != b'0') {
        return Err(Wrong::Small);
    }
    let named = Unit::after(suffix);
    let unit = match named.unwrap_or(usual) {
        Unit::Compact if named.is_none() => Unit::Bytes(1_000_000),
        unit => unit,
    };
    let size = unit.size(shape);
    let bytes = value * size as f64;
    let total = shape.sectors as i128;
    let mut at = match digits.parse::<u64>().ok().and_then(|n| n.checked_mul(size)) {
        // Without a fraction, nothing is rounded.
        Some(bytes) if fraction.bytes().all(|b| b == b'0') => i128::from(bytes / shape.sector),
        _ => (bytes / shape.sector as f64).min(1e18) as i128,
    };
    let power = matches!(unit, Unit::Bytes(n) if n.is_power_of_two());
    // The unit counts in the same way whether it stands with the number or was chosen before.
    let binary = match named {
        Some(_) => suffix.len() >= 3 && suffix.to_ascii_lowercase().ends_with("ib"),
        None => power,
    };
    let exact = matches!(unit, Unit::Sector | Unit::Byte) || power;
    if whole.is_some() {
        at = total - at;
        // The end of the disk is its last sector, for a rough number.
        if at == total && !(exact && binary) {
            at -= 1;
        }
    }
    let radius = if exact { 0 } else { i128::from((size / shape.sector).saturating_sub(1) / 2) };
    let range = [at - radius, at + radius];
    if at < 0 && range[1] < 0 || at >= total && range[0] >= total {
        return Err(Wrong::Outside);
    }
    let inside = |n: i128| n.clamp(0, total - 1) as u64;
    let open = binary && exact;
    Ok(Place { at: inside(at), range: range.map(inside), open })
}

/// Read a cylinder, a head, and a sector, with something between them.
fn read_chs(text: &str, shape: &Shape) -> Result<Place, Wrong> {
    let blank = |c: char| if c.is_ascii_punctuation() { ' ' } else { c };
    let spaced: String = text.chars().map(blank).collect();
    let numbers: Vec<_> = spaced.split(' ').map(str::parse::<u64>).collect();
    let [Ok(cylinder), Ok(head), Ok(sector)] = numbers[..] else {
        return Err(Wrong::Text(format!("\"{spaced}\" has invalid syntax for locations.")));
    };
    if head >= shape.heads {
        return Err(Wrong::Text(format!("The maximum head value is {}.", shape.heads - 1)));
    }
    if sector >= shape.track {
        return Err(Wrong::Text(format!("The maximum sector value is {}.", shape.track - 1)));
    }
    let at = cylinder
        .checked_mul(shape.cylinder())
        .and_then(|at| at.checked_add(head * shape.track + sector));
    match at.filter(|at| *at < shape.sectors) {
        Some(at) => Ok(Place::exact(at)),
        None => Err(Wrong::Outside),
    }
}

/// A number with about three digits.
fn short(value: f64) -> String {
    match value {
        v if v < 9.995 => format!("{v:.2}"),
        v if v < 99.95 => format!("{v:.1}"),
        v => format!("{v:.0}"),
    }
}

/// Show this many bytes.
fn show_bytes(bytes: u64, unit: Unit, shape: &Shape) -> String {
    let unit = match unit {
        Unit::Compact => [TERA, 1_000_000_000, 1_000_000, 1000]
            .into_iter()
            .find(|size| bytes >= 10 * size)
            .map(Unit::Bytes),
        unit => Some(unit),
    };
    let Some(unit) = unit else {
        return format!("{}B", short(bytes as f64));
    };
    match unit {
        Unit::Byte => format!("{bytes}B"),
        Unit::Sector => format!("{}s", bytes / shape.sector),
        Unit::Cylinder => format!("{}cyl", bytes / shape.sector / shape.cylinder()),
        Unit::Chs => {
            let at = bytes / shape.sector;
            let [cylinder, track] = [shape.cylinder(), shape.track];
            format!("{},{},{}", at / cylinder, at / track % shape.heads, at % track)
        }
        unit => {
            let value = bytes as f64 / unit.size(shape) as f64;
            format!("{}{}", short(value), unit.name())
        }
    }
}

impl Shape {
    /// The start of a sector.
    pub fn show(&self, at: u64, unit: Unit) -> String {
        show_bytes(at * self.sector, unit, self)
    }
    /// The last byte of a sector.
    pub fn show_end(&self, at: u64, unit: Unit) -> String {
        show_bytes((at + 1) * self.sector - 1, unit, self)
    }
    /// The size of the disk, which is the place of its last sector where cylinders count.
    pub fn show_size(&self, unit: Unit) -> String {
        match unit.is_old() {
            true => self.show(self.sectors - 1, unit),
            false => self.show(self.sectors, unit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk of 200 MiB.
    const DISK: Shape = Shape { sector: 512, sectors: 409600, heads: 255, track: 63 };

    fn at(text: &str) -> u64 {
        read(text, Unit::Compact, &DISK).unwrap().at
    }

    #[test]
    fn a_number_is_as_exact_as_its_unit() {
        let range = |text| read(text, Unit::Compact, &DISK).unwrap().range;
        assert_eq!((at("50%"), range("50%")), (204800, [202753, 206847]));
        assert_eq!(range("0%"), [0, 2047]);
        assert_eq!((at("10MB"), range("10MB")), (19531, [18555, 20507]));
        assert_eq!((at("10"), at("10mb"), at("10M")), (19531, 19531, 19531));
        for exact in ["1MiB", "2048s", "1048576B", "1024KiB"] {
            assert_eq!((at(exact), range(exact)), (2048, [2048; 2]), "{exact}");
        }
    }

    #[test]
    fn a_minus_counts_from_the_end() {
        assert_eq!((at("-1s"), at("-1MiB")), (409599, 407552));
        assert_eq!((at("-0"), at("100%"), at("-100%")), (409599, 409599, 0));
    }

    /// 2MiB is where a partition starts, and also where the one before it ends.
    #[test]
    fn a_binary_unit_leaves_its_sector_to_the_next() {
        let end = |text| read(text, Unit::Compact, &DISK).unwrap().end_of(2048).at;
        assert_eq!((end("2MiB"), end("4096s"), end("1MiB")), (4095, 4096, 2048));
    }

    #[test]
    fn cylinders_and_what_is_no_place() {
        assert_eq!((at("1,2,3"), at("2cyl")), (16065 + 2 * 63 + 3, 2 * 16065));
        let wrong = |text| read(text, Unit::Compact, &DISK).unwrap_err();
        assert_eq!((wrong("abc"), wrong(""), wrong("0.5MB")), (Wrong::Number, Wrong::Number, Wrong::Small));
        assert_eq!((wrong("300MB"), wrong("409600s"), wrong("-300MB")), (Wrong::Outside, Wrong::Outside, Wrong::Outside));
        assert_eq!(wrong("99999999999999999999s"), Wrong::Outside);
        // The last two bytes of a unit need not begin a character.
        for text in ["5s\u{fffd}", "5M€", "5%é", "5é"] {
            let _ = read(text, Unit::Compact, &DISK);
        }
        assert_eq!(wrong("1,255,0"), Wrong::Text("The maximum head value is 254.".into()));
        assert_eq!(wrong("1,x,0"), Wrong::Text("\"1 x 0\" has invalid syntax for locations.".into()));
    }

    #[test]
    fn numbers_have_about_three_digits() {
        let show = |at, unit| DISK.show(at, unit);
        assert_eq!((show(2048, Unit::Compact), DISK.show_size(Unit::Compact)), ("1049kB".into(), "210MB".into()));
        assert_eq!((show(2048, Unit::Bytes(1 << 20)), show(2048, Unit::Percent)), ("1.00MiB".into(), "0.50%".into()));
        assert_eq!((show(16065 + 64, Unit::Chs), DISK.show_end(2047, Unit::Byte)), ("1,1,1".into(), "1048575B".into()));
    }
}
