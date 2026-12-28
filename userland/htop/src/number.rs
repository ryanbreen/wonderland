//! How the columns show sizes, counts, times, and rates: always the same width, with the
//! larger parts in colors.
use crate::{
    cells::{Line, Style},
    theme::{El, Theme},
};

/// Styles of the digits, from the largest part down. Without the highlight all are plain.
pub struct Colors {
    pub large: Style,
    pub giga: Style,
    pub mega: Style,
    pub plain: Style,
    /// The last digits of a long count, and zeros.
    pub shadow: Style,
    /// For values that are nothing, whether the highlight is on or not.
    pub zero: Style,
    /// For a share of all there is, or more.
    pub full: Style,
}
impl Colors {
    pub fn new(theme: &Theme, highlight: bool) -> Self {
        let plain = theme.get(El::Text);
        let part = |el| if highlight { theme.get(el) } else { plain };
        Self {
            large: part(El::Large),
            giga: part(El::Giga),
            mega: part(El::Mega),
            plain,
            shadow: part(El::Shadow),
            zero: theme.get(El::Shadow),
            full: theme.get(El::Mega),
        }
    }
    fn of(&self, unit: usize) -> Style {
        match unit {
            0 => self.plain,
            1 => self.mega,
            2 => self.giga,
            _ => self.large,
        }
    }
}
const UNITS: [char; 6] = ['K', 'M', 'G', 'T', 'P', 'E'];

/// A size in KiB in five columns, and a space.
pub fn size(line: &mut Line, kib: Option<u64>, c: &Colors) {
    let Some(kib) = kib else {
        return line.push("  N/A ", c.zero);
    };
    if kib < 1000 {
        return line.push(&format!("{kib:5} "), c.plain);
    }
    if kib < 100_000 {
        line.push(&format!("{:2}", kib / 1000), c.mega);
        line.push(&format!("{:03} ", kib % 1000), c.plain);
        return;
    }
    let (mut value, mut unit) = (kib, 0);
    loop {
        // The value in this unit has no short form, so the next one shows some of its digits.
        let hundredths = u128::from(value) * 100 / 1024;
        (value, unit) = (value / 1024, unit + 1);
        let letter = UNITS[unit.min(UNITS.len() - 1)];
        if hundredths < 10_000 {
            let fraction = if hundredths < 1000 {
                format!(".{:02}", hundredths % 100)
            } else {
                format!(".{}", hundredths % 100 / 10)
            };
            line.push(&(hundredths / 100).to_string(), c.of(unit));
            line.push(&fraction, c.of(unit - 1));
            line.push(&letter.to_string(), c.of(unit));
            return line.push(" ", c.plain);
        }
        if value < 1000 {
            line.push(&format!("{value:4}{letter} "), c.of(unit));
            return;
        }
        if value < 10_000 {
            line.push(&(value / 1000).to_string(), c.of(unit + 1));
            line.push(&format!("{:03}{letter} ", value % 1000), c.of(unit));
            return;
        }
        if unit + 1 == UNITS.len() {
            return line.push(&format!("{value:4}{letter} "), c.of(unit));
        }
    }
}

/// A count in eleven columns, and a space. Of a very large one the last digits are left out.
pub fn count(line: &mut Line, value: Option<u64>, c: &Colors) {
    let Some(value) = value else {
        return line.push("        N/A ", c.zero);
    };
    let mut parts: Vec<(String, Style)> = Vec::new();
    match value {
        0..1000 => parts.push((
            value.to_string(),
            if value == 0 { c.zero_count() } else { c.shadow },
        )),
        1000..10_000_000_000 => {
            let styles = [c.shadow, c.plain, c.mega, c.large];
            split(value, &styles, &mut parts);
        }
        10_000_000_000..100_000_000_000_000 => {
            split(value / 1000, &[c.plain, c.mega, c.large], &mut parts)
        }
        _ => split(value / 1_000_000, &[c.mega, c.large], &mut parts),
    }
    let used: usize = parts.iter().map(|p| p.0.len()).sum();
    line.push(&" ".repeat(11usize.saturating_sub(used)), c.plain);
    for (text, style) in parts {
        line.push(&text, style);
    }
    line.push(" ", c.plain);
}
/// Three digits each, the last ones in the first style.
fn split(mut value: u64, styles: &[Style], parts: &mut Vec<(String, Style)>) {
    let mut found = Vec::new();
    for (n, &style) in styles.iter().enumerate() {
        if value >= 1000 && n + 1 < styles.len() {
            found.push((format!("{:03}", value % 1000), style));
            value /= 1000;
        } else {
            found.push((value.to_string(), style));
            break;
        }
    }
    found.reverse();
    parts.extend(found);
}
impl Colors {
    fn zero_count(&self) -> Style {
        self.shadow
    }
}

/// A time in hundredths of a second, in eight columns and a space.
pub fn time(line: &mut Line, hundredths: u64, c: &Colors) {
    if hundredths == 0 {
        return line.push(" 0:00.00 ", c.shadow);
    }
    let seconds = hundredths / 100;
    let (minutes, hours) = (seconds / 60, seconds / 3600);
    if hours == 0 {
        return line.push(
            &format!("{minutes:2}:{:02}.{:02} ", seconds % 60, hundredths % 100),
            c.plain,
        );
    }
    let days = hours / 24;
    if days == 0 {
        line.push(&format!("{hours:2}h"), c.mega);
        line.push(
            &format!("{:02}:{:02} ", minutes % 60, seconds % 60),
            c.plain,
        );
    } else if days < 10 {
        line.push(&format!("{days}d"), c.giga);
        line.push(&format!("{:02}h", hours % 24), c.mega);
        line.push(&format!("{:02}m ", minutes % 60), c.plain);
    } else if days < 365 {
        line.push(&format!("{days:4}d"), c.giga);
        line.push(&format!("{:02}h ", hours % 24), c.mega);
    } else if days < 365_000 {
        line.push(&format!("{:3}y", days / 365), c.large);
        line.push(&format!("{:03}d ", days % 365), c.giga);
    } else {
        line.push(&format!("{:7}y ", days / 365), c.large);
    }
}

/// Bytes in a second, in eleven columns and a space.
pub fn rate(line: &mut Line, bytes: Option<f64>, c: &Colors) {
    let Some(mut value) = bytes else {
        return line.push("        N/A ", c.zero);
    };
    if value < 0.005 {
        return line.push("   0.00 B/s ", c.zero);
    }
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    let letter = if unit == 0 {
        "B"
    } else {
        ["K", "M", "G", "T", "P", "E"][unit - 1]
    };
    let style = match unit {
        0 | 1 => c.plain,
        2 => c.mega,
        _ => c.large,
    };
    line.push(&format!("{value:7.2} {letter}/s "), style);
}

/// A share in hundredths, in `width` columns and a space.
pub fn percent(line: &mut Line, value: Option<f32>, width: usize, c: &Colors) {
    match value.filter(|v| v.is_finite()) {
        None => line.push(&format!("{:>width$} ", "N/A"), c.zero),
        Some(v) if v < 0.05 => line.push(&format!("{:>width$} ", "0.0"), c.zero),
        Some(v) if v >= 99.9 => {
            let text = if width == 4 {
                "100".into()
            } else {
                format!("{v:.1}")
            };
            line.push(&format!("{text:>width$} "), c.full);
        }
        Some(v) => line.push(&format!("{v:width$.1} "), c.plain),
    }
}

/// A size in KiB as the meters write it, in as few characters as show three digits.
pub fn human(kib: f64) -> String {
    let (mut value, mut unit) = (kib, 0);
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    let digits = match value {
        _ if unit == 0 => 0,
        v if v <= 9.99 => 2,
        v if v <= 99.9 => 1,
        _ => 0,
    };
    format!("{value:.digits$}{}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> Colors {
        Colors::new(&Theme::new(0, 256), true)
    }
    fn shown(f: impl Fn(&mut Line)) -> String {
        let mut line = Line::default();
        f(&mut line);
        line.text()
    }

    // From captures of Debian's htop for the same values.
    #[test]
    fn sizes_keep_their_width() {
        let c = colors();
        for (kib, text) in [
            (0, "    0 "),
            (999, "  999 "),
            (1000, " 1000 "),
            (99_999, "99999 "),
            (100_000, "97.6M "),
            (100_352, "98.0M "),
            (1_023_999, " 999M "),
            (1_024_000, "1000M "),
            (9999 << 10, "9999M "),
            (10_000 << 10, "9.76G "),
            (99 * 1_048_576 + 1_040_000, "99.9G "),
            (100 << 20, " 100G "),
            (1024 << 20, "1024G "),
            (10_000 << 20, "9.76T "),
            (5000 << 30, "5000T "),
        ] {
            assert_eq!(shown(|l| size(l, Some(kib), &c)), text, "{kib}");
        }
    }

    #[test]
    fn counts_leave_out_what_does_not_fit() {
        let c = colors();
        for (n, text) in [
            (0, "          0 "),
            (1000, "       1000 "),
            (1_234_567_890, " 1234567890 "),
            (12_345_678_901, "   12345678 "),
            (16_492_674_416_640, "16492674416 "),
            (164_926_744_166_400, "  164926744 "),
        ] {
            assert_eq!(shown(|l| count(l, Some(n), &c)), text);
        }
    }

    #[test]
    fn times_and_rates() {
        let c = colors();
        for (ticks, text) in [
            (0, " 0:00.00 "),
            (359_999, "59:59.99 "),
            (360_100, " 1h00:01 "),
            (8_650_000, "1d00h01m "),
            (8_640_000 * 10, "  10d00h "),
            (8_640_000 * 365, "  1y000d "),
            (8_640_000 * 365 * 101, "101y000d "),
            (8_640_000 * 365 * 9999, "   9999y "),
        ] {
            assert_eq!(shown(|l| time(l, ticks, &c)), text);
        }
        assert_eq!(shown(|l| rate(l, Some(0.), &c)), "   0.00 B/s ");
        assert_eq!(shown(|l| rate(l, Some(1587.2), &c)), "   1.55 K/s ");
        assert_eq!(human(1_048_572.), "1024M");
        assert_eq!(human(8_122_268.), "7.75G");
        assert_eq!(human(13_338.), "13.0M");
    }
}
