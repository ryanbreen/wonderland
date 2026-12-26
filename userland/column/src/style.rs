//! The colors and attributes that sequences of ECMA-48 (SGR) lead to.
use std::fmt;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Color {
    /// By its code, such as 31.
    Named(u8),
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// What the text after some sequences looks like. It is as large after a million of them as
/// after one.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Style {
    /// Of the text, what is behind it, and the lines at it: codes 38, 48, and 58.
    colors: [Option<Color>; 3],
    /// A bit for each code from 1 to 63 that is on, such as bold.
    attributes: u64,
}

/// The codes of a sequence that sets colors, or none if it is another.
pub fn codes(sequence: &str) -> Option<&str> {
    let codes = sequence.strip_prefix("\x1b[")?.strip_suffix('m')?;
    let ok = |b: u8| b.is_ascii_digit() || b == b';' || b == b':';
    codes.bytes().all(ok).then_some(codes)
}

/// An empty number is 0, and one that is too large is no code.
fn number(text: &str) -> u8 {
    if text.is_empty() {
        0
    } else {
        text.parse().unwrap_or(u8::MAX)
    }
}

impl Style {
    pub fn apply(&mut self, codes: &str) {
        let mut codes = codes.split(';');
        while let Some(code) = codes.next() {
            let mut parts = code.split(':').map(number);
            let first = parts.next().unwrap_or(0);
            let (off, on): (&[u8], bool) = match first {
                0 => {
                    *self = Self::default();
                    continue;
                }
                30..=37 | 90..=97 => {
                    self.colors[0] = Some(Color::Named(first));
                    continue;
                }
                40..=47 | 100..=107 => {
                    self.colors[1] = Some(Color::Named(first));
                    continue;
                }
                38 | 48 | 58 => {
                    let color = if code.contains(':') {
                        let kind = parts.next();
                        let parts: Vec<u8> = parts.take(4).collect();
                        match (kind, &parts[..]) {
                            (Some(5), &[index, ..]) => Some(Color::Indexed(index)),
                            // The number of a color space can come first.
                            (Some(2), &[_, r, g, b] | &[r, g, b]) => Some(Color::Rgb(r, g, b)),
                            _ => None,
                        }
                    } else {
                        let mut next = || codes.next().map(number);
                        match next() {
                            Some(5) => next().map(Color::Indexed),
                            Some(2) => (|| Some(Color::Rgb(next()?, next()?, next()?)))(),
                            _ => None,
                        }
                    };
                    let at = usize::from(first / 10 - 3);
                    self.colors[at] = color.or(self.colors[at]);
                    continue;
                }
                39 | 49 | 59 => {
                    self.colors[usize::from(first / 10 - 3)] = None;
                    continue;
                }
                // What a code turns off, and whether it is on then itself.
                4 => (&[4, 21], parts.next() != Some(0)),
                21 => (&[4], true),
                5 | 6 => (&[5, 6], true),
                11..=20 => (&[11, 12, 13, 14, 15, 16, 17, 18, 19, 20], true),
                1..=9 | 51..=53 => (&[], true),
                10 => (&[11, 12, 13, 14, 15, 16, 17, 18, 19, 20], false),
                22 => (&[1, 2], false),
                23 => (&[3, 20], false),
                24 => (&[4, 21], false),
                25 => (&[5, 6], false),
                27..=29 => (&[7, 8, 9][usize::from(first - 27)..][..1], false),
                54 => (&[51, 52], false),
                55 => (&[53], false),
                _ => continue,
            };
            for code in off {
                self.attributes &= !(1 << code);
            }
            if on {
                self.attributes |= 1 << first;
            }
        }
    }
}

/// One sequence that leads to this from nothing, or no text if there is nothing to set.
impl fmt::Display for Style {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if *self == Self::default() {
            return Ok(());
        }
        let mut start = "\x1b[";
        for code in (1..64).filter(|code| self.attributes & (1 << code) != 0) {
            write!(f, "{start}{code}")?;
            start = ";";
        }
        for (color, what) in self.colors.iter().zip([38, 48, 58]) {
            match color {
                None => continue,
                Some(Color::Named(code)) => write!(f, "{start}{code}")?,
                Some(Color::Indexed(index)) => write!(f, "{start}{what};5;{index}")?,
                Some(Color::Rgb(r, g, b)) => write!(f, "{start}{what};2;{r};{g};{b}")?,
            }
            start = ";";
        }
        f.write_str("m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_style_is_what_the_sequences_lead_to() {
        let after = |codes: &str| {
            let mut style = Style::default();
            style.apply(codes);
            style.to_string()
        };
        for (codes, left) in [
            ("1;31", "\x1b[1;31m"),
            ("1;31;22", "\x1b[31m"),
            ("31;32;44;39", "\x1b[44m"),
            ("31;", ""),
            ("4;1;21;24", "\x1b[1m"),
            ("4:3;4:0", ""),
            ("38;5;9;48;2;1;2;3", "\x1b[38;5;9;48;2;1;2;3m"),
            ("38:2::1:2:3;58:5:7;1", "\x1b[1;38;2;1;2;3;58;5;7m"),
            ("38;5", ""),
            ("7;999;97", "\x1b[7;97m"),
        ] {
            assert_eq!(after(codes), left, "{codes}");
        }
        assert_eq!(codes("\x1b[2K"), None);
        assert_eq!(codes("\x1b[>4;2m"), None);
        assert_eq!(codes("\x1b[m"), Some(""));
        let mut style = Style::default();
        for n in 0..100_000 {
            style.apply(&format!("38;2;{};{};7", n % 256, n / 256 % 256));
        }
        assert_eq!(style.to_string(), "\x1b[38;2;159;134;7m");
    }
}
