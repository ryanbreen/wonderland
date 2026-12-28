//! Coreutils block counts, human sizes and individual numeric printf fields.
#![forbid(unsafe_code)]
use bu_nls::{numbers, Numbers};

pub mod escape;
pub mod tabs;

/// Parse the hexadecimal floating-point prefix shared by printf and sleep.
/// Consume hex digits before considering units: the d in 0x1d is a digit.
pub fn hex_prefix(text: &str) -> Option<(f64, usize)> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let mut rest = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))?;
    let mut fraction = false;
    let mut any = false;
    let mut mantissa = 0u64;
    let mut power = 0i32;
    while let Some(&byte) = rest.as_bytes().first() {
        if byte == b'.' && !fraction {
            fraction = true;
        } else if let Some(digit) = char::from(byte).to_digit(16) {
            any = true;
            if mantissa <= u64::MAX >> 4 {
                mantissa = (mantissa << 4) | u64::from(digit);
            } else {
                power += 4;
            }
            if fraction {
                power -= 4;
            }
        } else {
            break;
        }
        rest = &rest[1..];
    }
    if !any {
        return None;
    }
    if let Some(exponent) = rest.strip_prefix(['p', 'P']) {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        let tail = digits.trim_start_matches(|c: char| c.is_ascii_digit());
        if tail.len() != digits.len() {
            let number = &exponent[..exponent.len() - tail.len()];
            power = power.saturating_add(number.parse().unwrap_or(if number.starts_with('-') {
                i32::MIN
            } else {
                i32::MAX
            }));
            rest = tail;
        }
    }
    let mut value = mantissa as f64;
    if mantissa != 0 {
        // Scale in two steps so a small exponent can yield a subnormal.
        let first = power.clamp(-1022, 1023);
        value *= 2f64.powi(first);
        value *= 2f64.powi((power - first).clamp(-1022, 1023));
    }
    Some((
        if text.starts_with('-') { -value } else { value },
        text.len() - rest.len(),
    ))
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Scale {
    Si,
    Iec,
    IecI,
}
const PREFIXES: &[u8] = b"KMGTPEZYRQ";

impl Scale {
    /// Round positive sizes upwards. Keep one decimal below ten scaled units.
    /// The largest supported prefix is Q; never multiply the byte count by ten.
    pub fn format(self, bytes: u128) -> String {
        let base: u128 = if self == Self::Si { 1000 } else { 1024 };
        if bytes < base {
            return bytes.to_string();
        }
        let mut unit = base;
        let mut power = 1;
        while power < PREFIXES.len() && bytes.div_ceil(unit) >= base {
            unit *= base;
            power += 1;
        }
        let suffix = if self == Self::Si && power == 1 {
            'k'
        } else {
            PREFIXES[power - 1] as char
        };
        let i = if self == Self::IecI { "i" } else { "" };
        let whole = bytes / unit;
        let tenths = ((bytes % unit) * 10).div_ceil(unit);
        if whole < 10 && whole * 10 + tenths < 100 {
            let scaled = whole * 10 + tenths;
            format!("{}.{}{suffix}{i}", scaled / 10, scaled % 10)
        } else {
            format!("{}{suffix}{i}", bytes.div_ceil(unit))
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BlockSize {
    Human(Scale),
    Fixed(std::num::NonZeroU128, String),
}
impl BlockSize {
    pub fn parse(spec: &str) -> Option<Self> {
        let spec = spec.strip_prefix('\'').unwrap_or(spec);
        match spec {
            "human-readable" => return Some(Self::Human(Scale::Iec)),
            "si" => return Some(Self::Human(Scale::Si)),
            _ => (),
        }
        let digits = spec
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(spec.len());
        let (n, suffix) = spec.split_at(digits);
        let count = if n.is_empty() {
            1
        } else {
            n.parse::<u128>().ok()?
        };
        let factor = match suffix {
            "" if digits > 0 => 1,
            "b" => 512,
            "B" => 1,
            _ => {
                let (&first, rest) = suffix.as_bytes().split_first()?;
                let first = if first == b'k' { b'K' } else { first };
                let power = PREFIXES.iter().position(|&p| p == first)? + 1;
                let base: u128 = match rest {
                    b"" | b"iB" => 1024,
                    b"B" => 1000,
                    _ => return None,
                };
                base.pow(power as u32)
            }
        };
        let size = std::num::NonZeroU128::new(count.checked_mul(factor)?)?;
        let label = if digits == 0 {
            suffix.to_owned()
        } else {
            String::new()
        };
        Some(Self::Fixed(size, label))
    }
    /// Pass the command-specific value first, then BLOCK_SIZE and BLOCKSIZE.
    /// BLOCKSIZE and POSIXLY_CORRECT affect block counts only.
    pub fn resolve(
        command: Option<&str>,
        block_size: Option<&str>,
        blocksize: Option<&str>,
        posix: bool,
        file_size: bool,
    ) -> Option<Self> {
        let fallback = if file_size {
            "1"
        } else if posix {
            "512"
        } else {
            "1024"
        };
        Self::parse(
            command
                .or(block_size)
                .or(if file_size { None } else { blocksize })
                .unwrap_or(fallback),
        )
    }
    pub fn format(&self, bytes: u128) -> String {
        match self {
            Self::Human(scale) => scale.format(bytes),
            Self::Fixed(unit, label) => format!("{}{label}", bytes.div_ceil(unit.get())),
        }
    }
}

/// A number that has a binary point. The sign is apart from the text, and the text is
/// exact to its last place, which rounds to even.
pub trait Real {
    fn finite(&self) -> bool;
    fn nan(&self) -> bool;
    fn negative(&self) -> bool;
    fn fixed(&self, places: usize) -> String;
    /// One digit, a number of places, and the exponent: 1.25e-3.
    fn scientific(&self, places: usize) -> String;
    /// The same as digits without the point, and the exponent.
    fn digits(&self, places: usize) -> (String, i32) {
        apart(&self.scientific(places))
    }
    /// The bits, of which the last ones fill a number of hexadecimal digits after the
    /// point, and the power of two of the bit before the point.
    fn significand(&self) -> (u128, usize, i64);
}

/// The digits and the exponent of 1.25e-3.
fn apart(text: &str) -> (String, i32) {
    let (mantissa, exponent) = text.split_once('e').unwrap();
    (mantissa.replace('.', ""), exponent.parse().unwrap())
}
/// A number without its sign times 10^PLACES, as an integer that is rounded once, half to even.
/// There is none when 128 bits do not hold it exactly before that.
fn scaled(value: f64, places: usize) -> Option<u64> {
    let (significand, _, exponent) = value.significand();
    // Less than 2^53 times less than 2^74.
    let ten = 10u128.checked_pow(u32::try_from(places).ok().filter(|n| *n <= 22)?)?;
    let exact = significand * ten;
    let shift = exponent - 52;
    if shift >= 0 {
        let shift = u32::try_from(shift).ok()?;
        return u64::try_from(exact)
            .ok()?
            .checked_mul(1u64.checked_shl(shift)?);
    }
    let shift = u32::try_from(-shift).ok().filter(|n| *n < 128)?;
    let whole = exact >> shift;
    let twice = (exact - (whole << shift)).checked_mul(2)?;
    let unit = 1u128 << shift;
    let up = twice > unit || twice == unit && whole % 2 == 1;
    u64::try_from(whole + u128::from(up)).ok()
}
/// Decimal digits with a point before the last places, if there are any.
fn pointed(digits: &str, places: usize) -> String {
    let mut text = String::with_capacity(digits.len().max(places) + 2);
    if digits.len() <= places {
        text.push_str("0.");
        text.extend(std::iter::repeat_n('0', places - digits.len()));
        text.push_str(digits);
        return text;
    }
    let (whole, rest) = digits.split_at(digits.len() - places);
    text.push_str(whole);
    if places != 0 {
        text.push('.');
        text.push_str(rest);
    }
    text
}

impl Real for f64 {
    fn finite(&self) -> bool {
        self.is_finite()
    }
    fn nan(&self) -> bool {
        self.is_nan()
    }
    fn negative(&self) -> bool {
        self.is_sign_negative()
    }
    fn fixed(&self, places: usize) -> String {
        match scaled(*self, places) {
            Some(n) => pointed(&n.to_string(), places),
            None => format!("{:.places$}", self.abs()),
        }
    }
    fn scientific(&self, places: usize) -> String {
        format!("{:.places$e}", self.abs())
    }
    fn digits(&self, places: usize) -> (String, i32) {
        let quick = || {
            // A guess that can be one off. Zero has none.
            let guess = self.abs().log10().floor();
            let mut exponent = guess.is_finite().then_some(guess as i32)?;
            let least = 10u64.checked_pow(u32::try_from(places).ok()?)?;
            let at = |exponent| scaled(*self, usize::try_from(places as i32 - exponent).ok()?);
            for _ in 0..3 {
                let n = at(exponent)?;
                // A number just below a power of ten can round up to it with too few digits.
                if n < least || n == least && at(exponent - 1)? / 10 < least {
                    exponent -= 1;
                } else if n / 10 >= least {
                    exponent += 1;
                } else {
                    return Some((n.to_string(), exponent));
                }
            }
            None
        };
        quick().unwrap_or_else(|| apart(&self.scientific(places)))
    }
    fn significand(&self) -> (u128, usize, i64) {
        let bits = self.abs().to_bits();
        let biased = bits >> 52;
        let exponent = if bits == 0 {
            0
        } else {
            biased.max(1) as i64 - 1023
        };
        let whole = (bits & ((1 << 52) - 1)) | (u64::from(biased != 0) << 52);
        (whole.into(), 13, exponent)
    }
}

fn float(value: &dyn Real, kind: char, precision: usize, alternate: bool) -> String {
    if !value.finite() {
        return if value.nan() { "nan" } else { "inf" }.into();
    }
    let general = kind == 'g';
    let precision = if general { precision.max(1) } else { precision };
    let mut text;
    let mut exponent = None;
    if kind == 'f' {
        text = value.fixed(precision);
    } else {
        let places = precision - usize::from(general);
        let (digits, exp) = value.digits(places);
        if general && exp >= -4 && exp < precision as i32 {
            text = pointed(&digits, (precision as i32 - exp - 1) as usize);
        } else {
            text = pointed(&digits, places);
            exponent = Some(exp);
        }
    }
    if alternate && !text.contains('.') {
        text.push('.');
    } else if general && !alternate && text.contains('.') {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    if let Some(exp) = exponent {
        text.push_str(&format!("e{exp:+03}"));
    }
    text
}

// Round the significand before splitting off its leading digit, keeping ties even.
fn hex_float(value: &dyn Real, precision: Option<usize>, alternate: bool) -> String {
    let (significand, all, exponent) = value.significand();
    let places = precision.unwrap_or(all);
    let keep = places.min(all);
    let unit = 1u128 << (4 * (all - keep));
    let high = significand / unit;
    let twice = (significand % unit) * 2;
    let rounded = high + u128::from(twice > unit || (twice == unit && high % 2 != 0));
    let mut keep = keep;
    let mut rounded = rounded;
    if precision.is_none() {
        // Without the zeros at the end.
        let zeros = (rounded.trailing_zeros() as usize / 4).min(keep);
        rounded >>= 4 * zeros;
        keep -= zeros;
    }
    let leading = rounded >> (4 * keep);
    let mut text = format!("{leading:x}");
    let more = if precision.is_some() {
        places - keep
    } else {
        0
    };
    if alternate || keep + more > 0 {
        text.push('.');
    }
    for place in (0..keep).rev() {
        let digit = (rounded >> (4 * place)) as u8 & 15;
        text.push(char::from(b"0123456789abcdef"[usize::from(digit)]));
    }
    text.extend(std::iter::repeat_n('0', more));
    text.push_str(&format!("p{exponent:+}"));
    text
}

fn integer(input: &str, signed: bool) -> Option<(bool, u64)> {
    let negative = input.starts_with('-');
    let text = input.strip_prefix(['+', '-']).unwrap_or(input);
    let (radix, digits) =
        if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
            (16, hex)
        } else if text.starts_with('0') {
            (8, text)
        } else {
            (10, text)
        };
    if digits.starts_with(['+', '-']) {
        return None;
    }
    let n = u64::from_str_radix(digits, radix).ok()?;
    if signed && n > i64::MAX as u64 + u64::from(negative) {
        return None;
    }
    if !signed && negative {
        Some((false, n.wrapping_neg()))
    } else {
        Some((negative && n != 0, n))
    }
}

/// Format one numeric conversion with literal flags, width and precision.
/// Accepts decimal floats and decimal, hex or octal integers. Dynamic widths are resolved by the caller.
/// Bound allocation for untrusted field sizes.
pub fn number(spec: &str, input: &str) -> Option<String> {
    String::from_utf8(number_in(spec, input, &numbers::C)?).ok()
}

/// The same for a number that is already read.
pub fn real(spec: &str, value: f64) -> Option<String> {
    String::from_utf8(real_in(spec, &value, &numbers::C)?).ok()
}

/// The same, with the marks of a locale. The input has the form of the C
/// locale. The flag ' puts marks between the groups of the digits. The width
/// counts the bytes of an integer and the characters of another number, as
/// Debian's C library does.
pub fn number_in(spec: &str, input: &str, numbers: &Numbers) -> Option<Vec<u8>> {
    field(spec, input, None, numbers)
}

/// The same for a number that is already read.
pub fn real_in(spec: &str, value: &dyn Real, numbers: &Numbers) -> Option<Vec<u8>> {
    field(spec, "", Some(value), numbers)
}

fn field(spec: &str, input: &str, value: Option<&dyn Real>, numbers: &Numbers) -> Option<Vec<u8>> {
    let rest = spec.strip_prefix('%')?;
    let body = rest.trim_start_matches(['#', '0', '-', '+', ' ', '\'']);
    let flags = &rest[..rest.len() - body.len()];
    let kind = body.chars().next_back()?;
    let layout = body.strip_suffix(kind)?;
    let (width, prec) = layout
        .split_once('.')
        .map_or((layout, None), |(w, p)| (w, Some(p)));
    let count = |s: &str| {
        if s.is_empty() {
            Some(0usize)
        } else {
            s.parse::<usize>().ok().filter(|&n| n <= 1_000_000)
        }
    };
    let width = count(width)?;
    let precision = match prec {
        Some(s) => Some(count(s)?),
        None => None,
    };
    let alt = flags.contains('#');
    let mut prefix = "";
    let negative;
    let signed = matches!(kind, 'd' | 'i');
    let floating = matches!(kind, 'f' | 'F' | 'g' | 'G' | 'e' | 'E' | 'a' | 'A');
    let mut zero = flags.contains('0') && !flags.contains('-');
    let mut zeros = 0;
    let digits = if floating {
        let parsed;
        let value = match value {
            Some(value) => value,
            None => {
                parsed = input.parse::<f64>().ok()?;
                &parsed
            }
        };
        negative = value.negative();
        zero &= value.finite();
        if matches!(kind, 'f' | 'F') && input.parse::<i128>().is_ok() {
            let mut text = input
                .trim_start_matches(['+', '-'])
                .trim_start_matches('0')
                .to_owned();
            if text.is_empty() {
                text.push('0');
            }
            let places = precision.unwrap_or(6);
            if places != 0 || alt {
                text.push('.');
                text.extend(std::iter::repeat_n('0', places));
            }
            text
        } else if matches!(kind, 'a' | 'A') && value.finite() {
            prefix = "0x";
            hex_float(value, precision, alt)
        } else {
            float(
                value,
                kind.to_ascii_lowercase(),
                precision.unwrap_or(6),
                alt,
            )
        }
    } else {
        zero &= precision.is_none();
        let n;
        (negative, n) = integer(input, signed)?;
        let mut raw = match kind {
            'd' | 'i' | 'u' => n.to_string(),
            'x' | 'X' => {
                if alt && n != 0 {
                    prefix = "0x";
                }
                format!("{n:x}")
            }
            'o' => format!("{n:o}"),
            _ => return None,
        };
        if n == 0 && precision == Some(0) {
            raw.clear();
        }
        zeros = precision.unwrap_or(0).saturating_sub(raw.len());
        if kind == 'o' && alt && zeros == 0 && !raw.starts_with('0') {
            prefix = "0";
        }
        raw
    };
    let sign = if signed || floating {
        if negative {
            "-"
        } else if flags.contains('+') {
            "+"
        } else if flags.contains(' ') {
            " "
        } else {
            ""
        }
    } else {
        ""
    };
    let grouped = flags.contains('\'');
    let digits = if grouped && matches!(kind, 'x' | 'X' | 'o') {
        numbers.group(digits.as_bytes()).into()
    } else {
        numbers.localize(digits.as_bytes(), grouped)
    };
    let columns = if floating {
        String::from_utf8_lossy(&digits).chars().count()
    } else {
        digits.len()
    };
    let length = sign.len() + prefix.len() + zeros + columns;
    let mut pad = width.saturating_sub(length);
    let mut out = Vec::with_capacity(length + pad);
    if zero {
        zeros += std::mem::take(&mut pad);
    } else if !flags.contains('-') {
        out.resize(std::mem::take(&mut pad), b' ');
    }
    let start = out.len();
    out.extend(sign.bytes().chain(prefix.bytes()));
    out.extend(std::iter::repeat_n(b'0', zeros));
    out.extend(&digits[..]);
    if kind.is_ascii_uppercase() {
        out[start..].make_ascii_uppercase();
    }
    out.resize(out.len() + pad, b' ');
    Some(out)
}

#[test]
fn quick_digits_are_exact_digits() {
    let check = |v: f64| {
        for places in [0, 1, 2, 3, 5, 6, 9, 14, 15, 16, 17, 19, 25] {
            assert_eq!(v.fixed(places), format!("{v:.places$}"), "{v:e} {places}");
            let (digits, exponent) = v.digits(places);
            let text = format!("{}e{exponent}", pointed(&digits, places));
            assert_eq!(text, format!("{v:.places$e}"), "{v:e} {places}");
        }
    };
    let mut quick = 0;
    let mut bits = 1u64;
    for i in 0..20_000u64 {
        bits = bits.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(i);
        // All numbers there are, some of everyday size, and halves of the last place.
        for v in [
            f64::from_bits(bits).abs(),
            (bits >> 40) as f64 / 1000.,
            (bits >> 30) as f64,
            (bits >> 50) as f64 / 64.,
            (bits % 1000) as f64 * 1e-7,
        ] {
            if v.is_finite() {
                check(v);
                quick += u32::from(scaled(v, 3).is_some());
            }
        }
    }
    for n in 0..23 {
        let v = 10f64.powi(n);
        [v, v.next_down(), v * (1. - 1e-15), v.next_up(), 1. / v, 0.5 / v, 9.5 * v, 0.].map(check);
    }
    [f64::MAX, f64::MIN_POSITIVE, 5e-324].map(check);
    assert!(quick > 60_000, "{quick}");
}
