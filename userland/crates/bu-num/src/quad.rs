//! IEEE 754 binary128, which is long double in the C library of 64-bit ARM. Text is
//! read and printed exactly, and rounds to even.
use super::nat::Nat;
use bu_fmt::Real;
use std::{cell::RefCell, collections::HashMap};

/// The bits of the significand, the one before the binary point included, and the powers
/// of two of the last bit of the smallest number and of the first bit of the largest.
struct Form {
    bits: i64,
    least: i64,
    most: i64,
}
const QUAD: Form = Form {
    bits: 113,
    least: -16494,
    most: 16383,
};
const DOUBLE: Form = Form {
    bits: 53,
    least: -1074,
    most: 1023,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// A whole number of the bits of a significand, times a power of two.
    Finite(u128, i64),
    Infinite,
    Nan,
}

/// All decimal digits of a size, and how many of them follow the point.
#[derive(Default)]
struct Exact {
    digits: Nat,
    scale: usize,
    /// What the last bit is worth in units of the last digit, once it is halved `zeros` times.
    unit: Nat,
    zeros: usize,
}

/// A dump of a file has many numbers, so every 128th power is kept.
fn power_of(base: u64, exponent: usize) -> Nat {
    type Known = HashMap<(u64, usize), Nat>;
    thread_local!(static KNOWN: RefCell<Known> = RefCell::default());
    let step = exponent / 128 * 128;
    let rest = Nat::small(base).pow(exponent - step);
    KNOWN.with_borrow_mut(|known| {
        let part = known.entry((base, step));
        rest.mul(part.or_insert_with(|| Nat::small(base).pow(step)))
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    negative: bool,
    kind: Kind,
}

/// The nearest number, and whether it is out of range: too large, or below the
/// normal numbers and inexact. `rest` says that some bits below are not zero.
fn round(whole: u128, power: i64, rest: bool, form: &Form) -> (Kind, bool) {
    if whole == 0 {
        return (Kind::Finite(0, form.least), rest);
    }
    let bits = i64::from(128 - whole.leading_zeros());
    let drop = (bits - form.bits).max(form.least - power);
    let (mut whole, mut power, mut inexact) = (whole, power, rest);
    if drop > 0 {
        let low = |bits: i64| whole.checked_shl(128 - bits as u32).unwrap_or(0);
        let half = drop <= 128 && whole >> (drop - 1) & 1 == 1;
        let below = rest
            || if drop > 128 {
                true
            } else {
                low(drop - 1) != 0 && drop > 1
            };
        whole = whole.checked_shr(drop as u32).unwrap_or(0);
        inexact = half || below;
        whole += u128::from(half && (below || whole % 2 == 1));
        power += drop;
    }
    // Keep the exponent of a normal number, so that each number has one form.
    let room = form.bits - i64::from(128 - whole.leading_zeros());
    let shift = room.min(power - form.least);
    if shift >= 0 {
        whole <<= shift;
    } else {
        whole >>= -shift;
    }
    power -= shift;
    if whole != 0 && power + form.bits - 1 > form.most {
        return (Kind::Infinite, true);
    }
    (
        Kind::Finite(whole, power),
        inexact && whole >> (form.bits - 1) == 0,
    )
}

fn small(n: &Nat) -> u128 {
    let add = |v: u128, &d: &u32| v * 1_000_000_000 + u128::from(d);
    n.as_limbs().iter().rev().fold(0, add)
}

/// The same as in `decimal` for a number of everyday size, in 128 bits: the quotient with
/// at least 114 bits, its power of two, and whether something is left.
fn divide(digits: &[u8], ten: i64) -> Option<(u128, i64, bool)> {
    let text = std::str::from_utf8(digits).ok().filter(|s| s.len() <= 38)?;
    let whole: u128 = text.parse().ok()?;
    let by = 10u128.pow(
        u32::try_from(ten.unsigned_abs())
            .ok()
            .filter(|&n| n <= 38)?,
    );
    if ten >= 0 {
        return Some((whole.checked_mul(by)?, 0, false));
    }
    let (mut quotient, mut rest, mut power) = (whole / by, whole % by, 0);
    while quotient >> 113 == 0 && rest != 0 {
        rest *= 2;
        quotient = quotient * 2 + u128::from(rest >= by);
        rest -= if rest >= by { by } else { 0 };
        power -= 1;
    }
    Some((quotient, power, rest != 0))
}

/// `digits` times ten to the power of `ten`.
fn decimal(digits: &[u8], ten: i64, form: &Form) -> (Kind, bool) {
    if let Some((quotient, power, rest)) = divide(digits, ten) {
        return round(quotient, power, rest, form);
    }
    let reversed: Vec<u8> = digits.iter().rev().map(|d| d - b'0').collect();
    let whole = Nat::new(&reversed);
    if whole.zero() {
        return round(0, 0, false, form);
    }
    let size = ten.saturating_add(whole.len() as i64);
    if size > 4934 {
        return (Kind::Infinite, true);
    } else if size < -4966 {
        return round(0, 0, true, form);
    }
    let (whole, by) = if ten >= 0 {
        (whole.shift(ten as usize), Nat::small(1))
    } else {
        (whole, Nat::small(1).shift(-ten as usize))
    };
    // Divide so that the quotient has a few bits more than the significand.
    let bits = |n: &Nat| {
        let head =
            (0..n.len().min(17)).fold(0., |v, i| v * 10. + f64::from(n.digit(n.len() - 1 - i)));
        head.log2() + (n.len() - n.len().min(17)) as f64 * std::f64::consts::LOG2_10
    };
    let power = (bits(&whole) - bits(&by)) as i64 - form.bits - 2;
    let two = power_of(2, power.unsigned_abs() as usize);
    let (quotient, rest) = if power < 0 {
        whole.mul(&two).div_rem(&by)
    } else {
        whole.div_rem(&by.mul(&two))
    };
    round(small(&quotient), power, !rest.zero(), form)
}

/// The number of the digits at the start of a text, and the rest of it.
fn exponent(text: &str) -> Option<(i64, &str)> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let rest = digits.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() == digits.len() {
        return None;
    }
    let far = if text.starts_with('-') {
        -1 << 40
    } else {
        1 << 40
    };
    let n = text[..text.len() - rest.len()].parse().unwrap_or(far);
    Some((n.clamp(-1 << 40, 1 << 40), rest))
}

impl Quad {
    /// Read the number that a text starts with, as strtold does. The second value is
    /// the rest of the text, and the third says that the number is out of range.
    pub fn read(text: &str) -> Option<(Self, &str, bool)> {
        Self::read_as(text, &QUAD)
    }
    /// The same as strtod does.
    pub fn read_double(text: &str) -> Option<(f64, &str, bool)> {
        let part = |c: char| c.is_ascii_digit() || "+-.eE".contains(c);
        let number = &text[..text.len() - text.trim_start_matches(part).len()];
        if let Some(value) = number.parse().ok().filter(|v: &f64| v.is_normal()) {
            return Some((value, &text[number.len()..], false));
        }
        let (Self { negative, kind }, rest, range) = Self::read_as(text, &DOUBLE)?;
        let bits = match kind {
            Kind::Infinite => f64::INFINITY.to_bits(),
            Kind::Nan => f64::NAN.to_bits(),
            Kind::Finite(n, _) if n >> 52 == 0 => n as u64,
            Kind::Finite(n, power) => {
                ((power - DOUBLE.least + 1) as u64) << 52 | n as u64 & ((1 << 52) - 1)
            }
        };
        let bits = bits | u64::from(negative) << 63;
        Some((f64::from_bits(bits), rest, range))
    }
    fn read_as<'a>(text: &'a str, form: &Form) -> Option<(Self, &'a str, bool)> {
        let body = text.strip_prefix(['+', '-']).unwrap_or(text);
        let negative = text.starts_with('-');
        for (word, kind) in [
            ("infinity", Kind::Infinite),
            ("inf", Kind::Infinite),
            ("nan", Kind::Nan),
        ] {
            let start = body.get(..word.len());
            if start.is_some_and(|s| s.eq_ignore_ascii_case(word)) {
                return Some((Self { negative, kind }, &body[word.len()..], false));
            }
        }
        let hex = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X"));
        let hex = hex.filter(|s| {
            let s = s.strip_prefix('.').unwrap_or(s);
            s.starts_with(|c: char| c.is_ascii_hexdigit())
        });
        let radix = if hex.is_some() { 16 } else { 10 };
        let body = hex.unwrap_or(body);
        let split = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_digit(radix)).len();
        let (whole, mut rest) = body.split_at(split(body));
        let mut fraction = "";
        if let Some(tail) = rest.strip_prefix('.') {
            let n = split(tail);
            if n != 0 || !whole.is_empty() {
                (fraction, rest) = tail.split_at(n);
            }
        }
        if whole.is_empty() && fraction.is_empty() {
            return None;
        }
        let marks = if radix == 16 { ['p', 'P'] } else { ['e', 'E'] };
        let (scale, rest) = rest
            .strip_prefix(marks)
            .and_then(exponent)
            .unwrap_or((0, rest));
        let digits = [whole, fraction].concat();
        let digits = digits.trim_start_matches('0');
        let (kind, range) = if radix == 10 {
            decimal(digits.as_bytes(), scale - fraction.len() as i64, form)
        } else {
            let (head, tail) = digits.split_at(digits.len().min(31));
            let head = u128::from_str_radix(head, 16).unwrap_or(0);
            let power = scale + 4 * (tail.len() as i64 - fraction.len() as i64);
            round(head, power, tail.bytes().any(|b| b != b'0'), form)
        };
        Some((Self { negative, kind }, rest, range))
    }

    pub fn from_bits(bits: u128) -> Self {
        let fraction = bits & ((1 << 112) - 1);
        let biased = (bits >> 112 & 0x7fff) as i64;
        let kind = match biased {
            0x7fff if fraction == 0 => Kind::Infinite,
            0x7fff => Kind::Nan,
            0 => Kind::Finite(fraction, QUAD.least),
            _ => Kind::Finite(fraction | 1 << 112, QUAD.least + biased - 1),
        };
        Self {
            negative: bits >> 127 == 1,
            kind,
        }
    }

    /// The fewest digits, from `least` on, that read as the same number.
    pub fn shortest(&self, least: usize) -> usize {
        let Kind::Finite(n, power) = self.kind else {
            return least;
        };
        let Exact {
            digits,
            unit,
            zeros,
            ..
        } = self.exact();
        // What rounds to a number is at most half of the last bit away. Below a power of
        // two, that bit is half as large.
        let narrow = n == 1 << (QUAD.bits - 1) && power > QUAD.least;
        let same = |count: &usize| {
            let drop = digits.len().saturating_sub(*count);
            let near = Self::to_place(&digits, drop).shift(drop);
            let (off, bits) = if near < digits {
                (digits.sub(&near), zeros + 1 + usize::from(narrow))
            } else {
                (near.sub(&digits), zeros + 1)
            };
            let off = off.mul(&Nat::small(2).pow(bits));
            off < unit || off == unit && n % 2 == 0
        };
        (least..36).find(same).unwrap_or(36)
    }
    pub fn is_subnormal(&self) -> bool {
        matches!(self.kind, Kind::Finite(n, _) if n != 0 && n >> (QUAD.bits - 1) == 0)
    }

    /// The whole part of a number of everyday size, what follows the point in units
    /// of a power of two, and that power.
    fn parts(&self) -> Option<(u128, u128, u32)> {
        let (n, power) = match self.kind {
            Kind::Finite(0, _) => (0, 0),
            Kind::Finite(n, power) => (n, i32::try_from(power).ok()?),
            _ => return None,
        };
        let zeros = n.trailing_zeros().min(power.min(0).unsigned_abs());
        let (n, power) = (n >> zeros, power + zeros as i32);
        if power >= 0 {
            let fits = n.leading_zeros() > power as u32;
            return fits.then(|| (n << power, 0, 0));
        }
        // Ten times the rest has to fit too.
        let bits = power.unsigned_abs();
        (bits <= 124).then(|| (n >> bits, n & ((1 << bits) - 1), bits))
    }
    /// The digits before the point, and those of so many places after it, in 128 bits.
    fn quick(&self, places: usize) -> Option<(String, usize)> {
        let (mut whole, mut rest, bits) = self.parts()?;
        let mut after = Vec::with_capacity(places);
        for _ in 0..places {
            rest *= 10;
            after.push(b'0' + (rest >> bits) as u8);
            rest &= (1 << bits) - 1;
        }
        let odd = after.last().map_or(whole % 2 == 1, |b| b % 2 == 1);
        if rest * 2 > 1 << bits || rest * 2 == 1 << bits && odd {
            let nines = after.iter().rev().take_while(|&&b| b == b'9').count();
            let at = places - nines;
            after[at..].fill(b'0');
            match at.checked_sub(1) {
                Some(at) => after[at] += 1,
                None => whole += 1,
            }
        }
        let mut out = whole.to_string();
        let point = out.len();
        out.extend(after.into_iter().map(char::from));
        Some((out, point))
    }
    /// The first digits of a number of everyday size, one more than PLACES, and the power
    /// of ten of the first.
    fn first(&self, places: usize) -> Option<(String, i64)> {
        let (whole, mut rest, bits) = self.parts()?;
        let mut text;
        let mut exponent: i64;
        if whole == 0 && rest == 0 {
            return Some(("0".repeat(places + 1), 0));
        } else if whole == 0 {
            exponent = 0;
            while rest >> bits == 0 {
                rest = (rest & ((1 << bits) - 1)) * 10;
                exponent -= 1;
            }
            text = self.quick(places + exponent.unsigned_abs() as usize)?.0;
            text.drain(..text.len() - text.trim_start_matches('0').len());
        } else {
            exponent = i64::from(whole.ilog10());
            match (exponent as usize).checked_sub(places) {
                Some(drop) if drop > 0 => {
                    let by = 10u128.pow(drop as u32);
                    let (kept, left) = (whole / by, whole % by);
                    let odd = kept % 2 == 1;
                    let up = left > by / 2 || left == by / 2 && (rest != 0 || odd);
                    text = (kept + u128::from(up)).to_string();
                }
                _ => text = self.quick(places - exponent as usize)?.0,
            }
        }
        // Nines that round up are one digit more.
        if text.len() > places + 1 {
            text.pop();
            exponent += 1;
        }
        Some((text, exponent))
    }

    fn exact(&self) -> Exact {
        let (n, power) = match self.kind {
            Kind::Finite(n, power) if n != 0 => (n, power),
            _ => return Exact::default(),
        };
        let zeros = i64::from(n.trailing_zeros()).min(-power.min(0));
        let (n, power) = (n >> zeros, power + zeros);
        let high = Nat::small((n >> 64) as u64).mul(&Nat::small(2).pow(64));
        let unit = power_of(if power < 0 { 5 } else { 2 }, power.unsigned_abs() as usize);
        Exact {
            digits: high.add(&Nat::small(n as u64)).mul(&unit),
            scale: power.min(0).unsigned_abs() as usize,
            unit,
            zeros: zeros as usize,
        }
    }
    /// The size to a number of places after the point, or before it, in units of the
    /// last place.
    fn to_place(digits: &Nat, drop: usize) -> Nat {
        let kept = digits.drop_digits(drop);
        let odd = kept.digit(0) % 2 == 1;
        let up = drop != 0
            && match digits.digit(drop - 1) {
                5 => odd || !digits.low_digits(drop - 1).zero(),
                digit => digit > 5,
            };
        if up {
            kept.add(&Nat::small(1))
        } else {
            kept
        }
    }
}

fn text(n: &Nat, least: usize) -> String {
    let places = (0..n.len().max(least)).rev();
    places.map(|i| char::from(b'0' + n.digit(i))).collect()
}

impl Real for Quad {
    fn finite(&self) -> bool {
        matches!(self.kind, Kind::Finite(..))
    }
    fn nan(&self) -> bool {
        self.kind == Kind::Nan
    }
    fn negative(&self) -> bool {
        self.negative
    }
    fn fixed(&self, places: usize) -> String {
        if let Some((mut out, point)) = self.quick(places) {
            if places != 0 {
                out.insert(point, '.');
            }
            return out;
        }
        self.long_fixed(places)
    }
    fn scientific(&self, places: usize) -> String {
        if let Some((mut out, exponent)) = self.first(places) {
            if places != 0 {
                out.insert(1, '.');
            }
            return format!("{out}e{exponent}");
        }
        self.long_scientific(places)
    }
    fn significand(&self) -> (u128, usize, i64) {
        match self.kind {
            Kind::Finite(n, power) if n != 0 => (n, 28, power + QUAD.bits - 1),
            _ => (0, 28, 0),
        }
    }
}

/// The same for numbers of all sizes.
impl Quad {
    fn long_fixed(&self, places: usize) -> String {
        let Exact { digits, scale, .. } = self.exact();
        let kept = Self::to_place(&digits, scale.saturating_sub(places));
        let known = scale.min(places);
        let mut out = text(&kept, known + 1);
        if places != 0 {
            out.insert(out.len() - known, '.');
            out.extend(std::iter::repeat_n('0', places - known));
        }
        out
    }
    fn long_scientific(&self, places: usize) -> String {
        let Exact { digits, scale, .. } = self.exact();
        let mut size = digits.len().max(1);
        let mut kept = Self::to_place(&digits, size.saturating_sub(places + 1));
        if kept.len() > places + 1 {
            kept = kept.drop_digits(1);
            size += 1;
        }
        let mut out = text(&kept, 1);
        out.extend(std::iter::repeat_n('0', places + 1 - out.len()));
        if places != 0 {
            out.insert(1, '.');
        }
        let exponent = if digits.zero() {
            0
        } else {
            size as i64 - 1 - scale as i64
        };
        format!("{out}e{exponent}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_way_gives_the_same_text() {
        let mut bits = 1u128;
        for i in 0..4000u32 {
            // Halves of a place, runs of nines, and any bits, at powers around the limits.
            let text = match i % 4 {
                0 => format!(
                    "{}.{}",
                    i / 8,
                    ["5", "25", "125", "0625", "5e-3"][i as usize % 5]
                ),
                1 => format!(
                    "{}.{}",
                    10u32.pow(i % 7) - 1,
                    &"999999999"[..i as usize % 9 + 1]
                ),
                2 => format!("{}e{}", i, i as i32 % 40 - 20),
                _ => format!("0x{:x}p{}", bits >> 15, i as i32 % 260 - 240),
            };
            bits = bits.wrapping_mul(0xda94_2042_e4dd_58b5).rotate_left(41) | 1;
            let quad = Quad::read(&text).unwrap().0;
            for places in [0, 1, 2, 5, 6, 17, 40] {
                assert_eq!(
                    quad.fixed(places),
                    quad.long_fixed(places),
                    "{text} {places}"
                );
                let (short, long) = (quad.scientific(places), quad.long_scientific(places));
                assert_eq!(short, long, "{text} {places}");
            }
        }
    }

    #[test]
    fn numbers_read_back_and_keep_the_range() {
        fn of(s: &str) -> (Quad, &str, bool) {
            Quad::read(s).unwrap()
        }
        for text in [
            "0.1",
            "1e4932",
            "123456789.125",
            "6.475175119438025110924438958227647e-4966",
        ] {
            let (quad, rest, range) = of(text);
            assert!(rest.is_empty() && !range || text.starts_with('6'), "{text}");
            assert_eq!(of(&quad.scientific(35)).0, quad, "{text}");
        }
        assert_eq!(
            of("0.1").0.scientific(39),
            "1.000000000000000000000000000000000048148e-1"
        );
        assert_eq!(of("2.5").0.fixed(0), "2");
        assert_eq!(of("-0").0.scientific(1), "0.0e0");
        assert_eq!(of("9.996").0.fixed(2), "10.00");
        assert_eq!(of("0x1.8p1x").1, "x");
        assert_eq!(of("0x").1, "x");
        assert!(of("1.2e4932").2 && of("1e-4940").2 && !of("0x1p-16494").2);
        fn double(s: &str) -> (f64, &str, bool) {
            Quad::read_double(s).unwrap()
        }
        for text in [
            "0.1",
            "1.7976931348623157e308",
            "5e-324",
            "-3e-310",
            "123456.75",
            "0",
        ] {
            assert_eq!(double(text).0, text.parse::<f64>().unwrap(), "{text}");
        }
        assert!(double("1e-310").2 && double("1.8e308").2 && !double("0x1p-1074").2);
        for text in [
            "0.1",
            "3",
            "1e4932",
            "0x1p-3000",
            "0x1p3000",
            "6e-4966",
            "1.23e-4950",
        ] {
            let quad = of(text).0;
            let count = quad.shortest(1);
            assert_eq!(of(&quad.scientific(count - 1)).0, quad, "{text}");
            assert!(
                count == 1 || of(&quad.scientific(count - 2)).0 != quad,
                "{text}"
            );
        }
        assert_eq!(of("1.0").0, Quad::from_bits(0x3fff << 112));
    }
}
