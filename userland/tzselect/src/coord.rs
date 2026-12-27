//! ISO 6709 compact coordinates used in zone1970.tab and by tzselect(1).
#[derive(Clone, Copy)]
pub struct Coord(f64, f64);

impl Coord {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let s = std::str::from_utf8(bytes).ok()?;
        let split = s.get(1..)?.find(['+', '-'])? + 1;
        let (lat, lon) = (angle(&s[..split])?, angle(&s[split..])?);
        (lat.abs() <= 90. && lon.abs() <= 180.).then(|| Self(lat.to_radians(), lon.to_radians()))
    }

    // The haversine is monotonic in great-circle distance, including
    // for sites on opposite sides of the international date line.
    pub fn distance(self, other: Self) -> f64 {
        let hav = |a: f64| (a / 2.).sin().powi(2);
        hav(self.0 - other.0) + self.0.cos() * other.0.cos() * hav(self.1 - other.1)
    }
}

/// Up to three digits are degrees, and up to two more pairs are minutes and seconds.
fn angle(s: &str) -> Option<f64> {
    let (sign, s) = match s.split_at_checked(1)? {
        ("+", s) => (1., s),
        ("-", s) => (-1., s),
        _ => return None,
    };
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let pairs = match digits {
        1..=3 => 0,
        4 | 5 => 1,
        6 | 7 => 2,
        _ => return None,
    };
    let (degrees, rest) = s.split_at(digits - 2 * pairs);
    let mut parts = vec![degrees];
    parts.extend((0..pairs).map(|i| &rest[2 * i..2 * i + 2]));
    // A fraction belongs to the last part.
    let fraction = rest[2 * pairs..].replace(',', ".");
    if !fraction.is_empty() && !fraction.starts_with('.') {
        return None;
    }
    let last = parts.pop()?.to_owned() + &fraction;
    let mut value = last.parse::<f64>().ok()?;
    for part in parts.iter().rev() {
        value = if value < 60. {
            part.parse::<f64>().ok()? + value / 60.
        } else {
            return None;
        };
    }
    Some(sign * value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dms_fraction_and_dateline() {
        let a = Coord::parse(b"+103000-1793000").unwrap();
        let b = Coord::parse(b"+1030.0+17930.0").unwrap();
        let c = Coord::parse(b"+10.50-174.5").unwrap();
        assert!(a.distance(b) < a.distance(c));
        assert!(Coord::parse(b"+1060-17930").is_none());
        assert!(Coord::parse(b"+10.50-181.0").is_none());
        // Digits that are missing at the start are zeros.
        for (short, full) in [
            ("+40-74", "+40-074"),
            ("+8.5+2.3", "+08.5+002.3"),
            ("+4852+22", "+4852+022"),
            ("+4852+0220", "+4852+00220"),
            ("+404200-740000", "+404200-0740000"),
        ] {
            let [short, full] = [short, full].map(|s| Coord::parse(s.as_bytes()));
            assert_eq!(short.map(|c| (c.0, c.1)), full.map(|c| (c.0, c.1)));
        }
    }
}
