use super::{Error, Nat, Number};
use std::{
    fmt::{self, Write},
    str::FromStr,
};

/// Strict decimal input for callers that do not use bc's digit clamping.
impl FromStr for Number {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        let (neg, body) = sign(s);
        let scale = places(body)?;
        let mag = Nat::read(body.as_bytes()).ok_or(Error::InvalidNumber)?;
        Ok(Self::new(neg, mag, scale))
    }
}

fn sign(s: &str) -> (bool, &str) {
    (s.starts_with('-'), s.strip_prefix(['-', '+']).unwrap_or(s))
}
fn places(body: &str) -> Result<usize, Error> {
    if body.is_empty() || body == "." {
        return Err(Error::InvalidNumber);
    }
    let mut points = body.bytes().rev().enumerate().filter(|(_, b)| *b == b'.');
    match (points.next(), points.next()) {
        (Some(_), Some(_)) => Err(Error::InvalidNumber),
        (point, _) => Ok(point.map_or(0, |(places, _)| places)),
    }
}

/// Unwrapped bc decimal form, e.g. -.25 for negative one quarter.
impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.decimal())
    }
}

impl Number {
    fn decimal(&self) -> String {
        let mut out = String::with_capacity(self.mag.len().max(self.scale) + 2);
        if self.negative {
            out.push('-');
        }
        if self.is_zero() {
            out.push('0');
            return out;
        }
        if self.scale == 0 {
            self.mag.write(&mut out);
            return out;
        }
        let whole = self.mag.len().saturating_sub(self.scale);
        let start = out.len();
        if whole == 0 {
            out.push('.');
            out.extend(std::iter::repeat_n('0', self.scale - self.mag.len()));
        }
        self.mag.write(&mut out);
        if whole != 0 {
            out.insert(start + whole, '.');
        }
        out
    }
    /// GNU bc accepts uppercase digits through Z. A digit that is too large counts as the
    /// largest that fits, unless it is the whole number, or all that is before a point.
    pub fn from_bc(s: &str, base: u32) -> Result<Self, Error> {
        if !(2..=36).contains(&base) {
            return Err(Error::InvalidBase);
        }
        let (neg, body) = sign(s);
        let scale = places(body)?;
        if base == 10 && body.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
            return s.parse();
        }
        let whole = body.split('.').next().unwrap_or_default();
        let alone = whole.trim_start_matches('0').len() == 1;
        let mut mag = Nat::default();
        for (i, c) in body.bytes().enumerate() {
            let d = match c {
                b'.' => continue,
                b'0'..=b'9' => c - b'0',
                b'A'..=b'Z' => c - b'A' + 10,
                _ => return Err(Error::InvalidNumber),
            };
            let d = u32::from(d);
            mag.step(
                base,
                if alone && i < whole.len() {
                    d
                } else {
                    d.min(base - 1)
                },
            );
        }
        if scale != 0 {
            mag = mag
                .shift(scale)
                .div_rem(&Nat::small(base.into()).pow(scale))
                .0;
        }
        Ok(Self::new(neg, mag, scale))
    }

    /// Format one number starting at column 0. BC_LINE_LENGTH counts
    /// both continuation bytes. Use 70 for the default or 0 to disable it.
    pub fn bc(&self, base: u32, line_length: usize) -> Result<String, Error> {
        if base < 2 {
            return Err(Error::InvalidBase);
        }
        let raw = if base == 10 || self.is_zero() {
            self.decimal()
        } else {
            self.convert(base)
        };
        let width = match line_length {
            0 => return Ok(raw),
            1 | 2 => 68,
            n => n - 2,
        };
        if raw.len() <= width {
            return Ok(raw);
        }
        let mut out = String::new();
        for (i, c) in raw.chars().enumerate() {
            if i != 0 && i % width == 0 {
                out.push_str("\\\n");
            }
            out.push(c);
        }
        Ok(out)
    }
    fn convert(&self, base: u32) -> String {
        let mut out = String::new();
        if self.negative {
            out.push('-');
        }
        let width = (base - 1).ilog10() as usize + 1;
        let digit = |out: &mut String, d: u32| {
            if base <= 16 {
                out.push(char::from(b"0123456789ABCDEF"[d as usize]));
            } else {
                if !out.ends_with('.') {
                    out.push(' ');
                }
                write!(out, "{d:0width$}").unwrap();
            }
        };
        let mut whole = self.mag.drop_digits(self.scale);
        let mut digits = Vec::new();
        while !whole.zero() {
            digits.push(whole.div_small(base));
        }
        for d in digits.into_iter().rev() {
            digit(&mut out, d);
        }
        if self.scale != 0 {
            out.push('.');
            let mut fraction = self.mag.low_digits(self.scale);
            // Emit the smallest k with base^k >= 10^scale. Keep this
            // comparison integral even near exact powers of ten.
            let mut precision = Nat::small(1);
            while precision.len() <= self.scale {
                fraction.step(base, 0);
                let d = fraction.drop_digits(self.scale).to_u64().unwrap();
                digit(&mut out, d as u32);
                fraction = fraction.low_digits(self.scale);
                precision.step(base, 0);
            }
        }
        out
    }
}
