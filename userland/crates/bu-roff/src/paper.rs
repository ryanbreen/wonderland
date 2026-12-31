//! Paper sizes by name (groff_font(5), "papersize"), in points: the height and
//! then the width.

/// The sizes of the United States, in inches.
const AMERICAN: &[(&str, f64, f64)] = &[
    ("letter", 11.0, 8.5),
    ("legal", 14.0, 8.5),
    ("tabloid", 17.0, 11.0),
    ("ledger", 11.0, 17.0),
    ("statement", 8.5, 5.5),
    ("executive", 10.0, 7.5),
    ("com10", 9.5, 4.125),
    ("monarch", 7.5, 3.875),
];

/// The largest sheet of each series of ISO 216, ISO 269, and DIN 476, in
/// millimeters. Each further one is half of the one before it.
const SERIES: &[(char, f64, f64)] = &[
    ('a', 1189.0, 841.0),
    ('b', 1414.0, 1000.0),
    ('c', 1297.0, 917.0),
    ('d', 1090.0, 771.0),
];

const MILLIMETER: f64 = 72.0 / 25.4;

/// The paper that a printer has when nothing says otherwise.
pub fn usual() -> [f64; 2] {
    let file = std::env::var("PAPERCONF").unwrap_or_else(|_| "/etc/papersize".into());
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let name = text.lines().next().unwrap_or("").trim();
    standard(name).unwrap_or([792.0, 612.0])
}

pub fn standard(name: &str) -> Option<[f64; 2]> {
    let name = name.to_lowercase();
    if let Some((_, high, wide)) = AMERICAN.iter().find(|(n, ..)| *n == name) {
        return Some([high * 72.0, wide * 72.0]);
    }
    if name == "dl" {
        return Some([220.0 * MILLIMETER, 110.0 * MILLIMETER]);
    }
    let mut chars = name.chars();
    let (letter, digit) = (chars.next()?, chars.next()?.to_digit(8)?);
    if chars.next().is_some() {
        return None;
    }
    let (_, mut high, mut wide) = *SERIES.iter().find(|(l, ..)| *l == letter)?;
    for _ in 0..digit {
        (high, wide) = (wide, (high / 2.0).floor());
    }
    Some([high * MILLIMETER, wide * MILLIMETER])
}

/// A length such as `8.5i`, in points.
fn length(text: &str) -> Option<f64> {
    let unit = text.chars().last()?;
    let scale = match unit {
        'i' => 72.0,
        'c' => 72.0 / 2.54,
        'p' => 1.0,
        'P' => 12.0,
        'z' => 0.001,
        _ => return None,
    };
    let number: f64 = text[..text.len() - 1].parse().ok()?;
    (number > 0.0 && number < 100_000.0).then_some(number * scale)
}

/// Two lengths with a comma between them.
pub fn pair(text: &str) -> Option<[f64; 2]> {
    let (first, second) = text.split_once(',')?;
    Some([length(first)?, length(second)?])
}

/// The paper of a name, of two lengths, or of a file that has one of these.
pub fn named(text: &str) -> Option<[f64; 2]> {
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        return pair(text);
    }
    standard(text).or_else(|| {
        let file = std::fs::read_to_string(text).ok()?;
        let line = file.lines().next()?.trim();
        pair(line).or_else(|| standard(line))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_have_their_standard_measures() {
        let close = |paper: Option<[f64; 2]>, high: f64, wide: f64| {
            let [a, b] = paper.unwrap();
            assert!((a - high).abs() < 0.1 && (b - wide).abs() < 0.1, "{a} {b}");
        };
        close(named("a4"), 841.9, 595.3);
        close(named("B5"), 708.7, 498.9);
        close(named("letter"), 792.0, 612.0);
        close(named("21c,14c"), 595.3, 396.9);
        assert_eq!(named("a9"), None);
        assert_eq!(named("5i"), None);
    }
}
