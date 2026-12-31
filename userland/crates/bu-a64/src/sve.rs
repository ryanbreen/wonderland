//! SVE and SME instructions, from a table of their encodings.
//!
//! `sve.txt` has a line for each instruction and alias: the 32 bits, with an `x` for each
//! bit of an operand, then `-` for an instruction or `a` and the condition of an alias,
//! the mnemonic, and the operands. It is made from the machine-readable description of
//! the A64 instruction set that Arm publishes. The operands are written as they are
//! printed, with parentheses for the braces, and a value in braces is a letter for what
//! it is, the fields it comes from (`LOW.WIDTH`, the highest bits first), and what is
//! done with them.
use super::*;
use std::fmt::Write;
use std::sync::OnceLock;

struct Row {
    mask: u32,
    value: u32,
    alias: Option<&'static str>,
    name: &'static str,
    args: &'static str,
}

/// The rows by the first byte of the instruction.
fn rows() -> &'static [Vec<Row>] {
    static ROWS: OnceLock<Vec<Vec<Row>>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let mut rows: Vec<Vec<Row>> = (0..256).map(|_| Vec::new()).collect();
        for line in include_str!("sve.txt").lines() {
            let mut words = line.splitn(4, ' ');
            let mut next = || words.next().unwrap_or("");
            let (bits, alias, name, args) = (next(), next(), next(), next());
            let of = |set: &[u8]| {
                bits.bytes()
                    .fold(0, |sum, b| sum << 1 | set.contains(&b) as u32)
            };
            let (mask, value) = (of(b"01"), of(b"1"));
            for (byte, list) in rows.iter_mut().enumerate() {
                if (byte as u32) << 24 & mask == value & 0xff00_0000 & mask {
                    list.push(Row {
                        mask,
                        value,
                        alias: alias.strip_prefix('a'),
                        name,
                        args,
                    });
                }
            }
        }
        rows
    })
}

/// None for an encoding that is not allocated.
pub(super) fn decode(w: Word, aliases: bool) -> Option<Inst> {
    rows()[w.bits(24, 8) as usize]
        .iter()
        .filter(|row| w.0 & row.mask == row.value)
        .filter(|row| {
            row.alias
                .is_none_or(|when| aliases && preferred(w, when).unwrap_or(false))
        })
        .find_map(|row| op(row.name, operands(w, row.args)?))
}

/// The value of the fields of `spec`, and how many bits it has.
fn fields(w: Word, spec: &str) -> Option<(u32, u32)> {
    spec.split(',').try_fold((0, 0), |(value, width), field| {
        let (lo, len) = field.split_once('.')?;
        let len = len.parse().ok()?;
        Some((value << len | w.bits(lo.parse().ok()?, len), width + len))
    })
}

fn preferred(w: Word, when: &str) -> Option<bool> {
    Some(match when {
        "" => true,
        "m" => mask_preferred(w)?,
        "1" => fields(w, "22.2,16.5")?.0.count_ones() == 1,
        "2" => fields(w, "22.2,16.5")?.0.count_ones() > 1,
        _ => {
            for pair in when.split('&') {
                let (a, b) = pair.split_once('=')?;
                let b = match b.strip_suffix('!') {
                    Some(value) => value.parse().ok()?,
                    None => fields(w, b)?.0,
                };
                if fields(w, a)?.0 != b {
                    return Some(false);
                }
            }
            true
        }
    })
}

/// The logical immediate of bits 5 to 17, replicated to 64 bits, and its element's size.
fn logical(w: Word) -> Option<(u64, u32)> {
    let value = integer::mask(Word(w.bits(5, 13) << 10 | 1 << 31))?;
    let size = [8, 16, 32]
        .into_iter()
        .find(|&size| value == value.rotate_right(size))
        .unwrap_or(64);
    // The element of the encoding, which can be wider than the value needs.
    let (n, s) = (w.bits(17, 1), w.bits(5, 6));
    let coded = 1 << (n << 6 | (!s & 63)).checked_ilog2()?;
    Some((value, size.max(coded).max(8)))
}

/// Arm ARM, SVEMoveMaskPreferred: whether DUP cannot express the same immediate.
fn mask_preferred(w: Word) -> Option<bool> {
    let (value, _) = logical(w)?;
    let value = value as i64;
    let low = if value as u8 == 0 { 15 } else { 7 };
    let same = |v: i64| v >> low == 0 || v >> low == -1;
    let halves = value as u64 == (value as u64).rotate_right(32);
    let quarters = value as u64 == (value as u64).rotate_right(16);
    let bytes = value as u64 == (value as u64).rotate_right(8);
    Some(
        !(same(value)
            || halves && same(value as i32 as i64)
            || quarters && (low == 15 || same(value as i16 as i64))
            || bytes),
    )
}

/// Applies `*N`, `+N`, `%N`, and `~N` (subtract from N) in the order they are written.
fn compute(mut value: i64, mut steps: &str) -> Option<i64> {
    while !steps.is_empty() {
        let end = steps[1..]
            .find(|c: char| !c.is_ascii_digit())
            .map_or(steps.len(), |at| at + 1);
        let number: i64 = steps[1..end].parse().ok()?;
        value = match steps.as_bytes()[0] {
            b'*' => value * number,
            b'+' => value + number,
            b'%' => value % number,
            _ => number - value,
        };
        steps = &steps[end..];
    }
    Some(value)
}

const PATTERNS: [&str; 14] = [
    "pow2", "vl1", "vl2", "vl3", "vl4", "vl5", "vl6", "vl7", "vl8", "vl16", "vl32", "vl64",
    "vl128", "vl256",
];

/// The operands of a row for one instruction. None if a value is reserved.
fn operands(w: Word, mut args: &str) -> Option<String> {
    let mut out = String::new();
    while let Some(at) = args.find(['{', '(', ')']) {
        out.push_str(&args[..at]);
        let rest = &args[at + 1..];
        args = match args.as_bytes()[at] {
            b'(' => {
                out.push('{');
                rest
            }
            b')' => {
                out.push('}');
                rest
            }
            _ => {
                let (code, rest) = rest.split_once('}')?;
                operand(w, code, &mut out)?;
                rest
            }
        };
    }
    out.push_str(args);
    Some(out)
}

fn operand(w: Word, code: &str, out: &mut String) -> Option<()> {
    let (kind, rest) = code.split_at(1);
    let end = rest.find(|c: char| !(c.is_ascii_digit() || ".,".contains(c)));
    let (spec, more) = rest.split_at(end.unwrap_or(rest.len()));
    let (value, width) = fields(w, spec)?;
    let signed = (value << (32 - width)) as i32 as i64 >> (32 - width);
    let letter = |index: u32| {
        more.as_bytes()
            .get(1 + index as usize)
            .filter(|b| b.is_ascii_lowercase())
            .map(|b| *b as char)
    };
    let done = match kind {
        "u" => write!(out, "{}", compute(value as i64, more)?),
        "s" => write!(out, "{}", compute(signed, more)?),
        // The registers of the outer products by a lookup: z20 to z23 and z28 to z31.
        "k" => write!(out, "{}", 20 + (value >> 2) * 8 + (value & 3)),
        // The registers of a list with a stride.
        "r" => {
            let low = width - 1;
            let number = (value >> low) * 16 + (value & ((1 << low) - 1));
            write!(out, "{}", compute(number as i64, more)?)
        }
        "T" => write!(out, "{}", letter(value)?),
        "V" => {
            let size = letter(value)?;
            let count = 16 >> "bhsd".find(size)?;
            write!(out, "{count}{size}")
        }
        // The element of a shift, which is the place of the highest bit.
        "h" => write!(out, "{}", letter(value.checked_ilog2()?)?),
        // The element of an index, which is the place of the lowest bit.
        "l" => write!(
            out,
            "{}",
            letter((value != 0).then(|| value.trailing_zeros())?)?
        ),
        "j" => {
            let (tag, _) = fields(w, &more[1..])?;
            write!(
                out,
                "{}",
                value >> (1 + (tag != 0).then(|| tag.trailing_zeros())?)
            )
        }
        "c" => {
            let choice = more[1..].split('|').nth(value as usize)?;
            if choice == "!" {
                return None;
            }
            write!(out, "{choice}")
        }
        "x" => write!(out, "{}", base(value)),
        "w" => write!(out, "{}", reg(value, false, true)),
        // An index that is left out when it is zero.
        "e" if value == 0 => Ok(()),
        "e" => write!(out, "[{value}]"),
        "X" => write!(out, "{}", x(value)),
        "W" => write!(out, "{}", reg(value, false, false)),
        "z" if value == 31 => write!(out, "zr"),
        "z" => write!(out, "{value}"),
        "E" => write!(
            out,
            "{}",
            ["b", "h", "s", "d"][logical(w)?.1.ilog2() as usize - 3]
        ),
        "L" => {
            let (value, size) = logical(w)?;
            write!(out, "#0x{:x}", value & (u64::MAX >> (64 - size)))
        }
        "F" => write!(out, "{}", simd::float(value)),
        // A shift: the number of fields with the element, and the amount after it.
        ">" | "<" => {
            let size = 8 << (value >> 3).checked_ilog2()?;
            let amount = match (kind, more) {
                ("<", _) => value - size,
                (_, ":1") => 2 * size - value,
                // Four registers are narrowed to a quarter of their size.
                _ => (64 << value.checked_ilog2()?.checked_sub(5)?) - value,
            };
            write!(out, "{amount}")
        }
        // An immediate of eight bits that can be shifted by eight more.
        "I" | "J" => {
            let mut parts = more[1..].split(':');
            let (shifted, _) = fields(w, parts.next()?)?;
            let (size, _) = fields(w, parts.next()?)?;
            if shifted == 1 && size == 0 {
                return None;
            }
            let value = if kind == "I" { signed } else { value as i64 };
            match (value, shifted) {
                (0, 1) => write!(out, "#0, lsl #8"),
                _ => write!(out, "#{}", value << (8 * shifted)),
            }
        }
        // A part of a memory operand that is left out when it is zero.
        "o" | "i" => {
            let (steps, mul) = more.split_once(':').unwrap_or((more, ""));
            let value = if kind == "i" { signed } else { value as i64 };
            match compute(value, steps)? {
                0 => Ok(()),
                value => write!(
                    out,
                    ", #{value}{}",
                    if mul.is_empty() { "" } else { ", mul vl" }
                ),
            }
        }
        // The register beside a vector of addresses is left out when it is zero.
        "y" if value == 31 => Ok(()),
        "Y" | "y" => match (value, &more[1..]) {
            (_, "") => write!(out, ", {}", x(value)),
            (_, shift) => write!(out, ", {}, {shift}", x(value)),
        },
        "P" => {
            let times = match more.strip_prefix(':') {
                Some(spec) => fields(w, spec)?.0 + 1,
                None => 1,
            };
            if value == 31 && times == 1 {
                return Some(());
            }
            let _ = match value {
                0..=13 => write!(out, ", {}", PATTERNS[value as usize]),
                29 => write!(out, ", mul4"),
                30 => write!(out, ", mul3"),
                31 => write!(out, ", all"),
                _ => write!(out, ", #{value}"),
            };
            match times {
                1 => Ok(()),
                _ => write!(out, ", mul #{times}"),
            }
        }
        "p" => match value & 7 {
            6 | 7 => write!(out, "#{value}"),
            low => write!(
                out,
                "{}l{}{}",
                if value & 8 == 0 { "pld" } else { "pst" },
                low / 2 + 1,
                if low & 1 == 0 { "keep" } else { "strm" }
            ),
        },
        "Z" => {
            tiles(value, out);
            Ok(())
        }
        _ => return None,
    };
    done.ok()
}

/// The tiles of ZERO: the widest that cover the bits, each a set of 64-bit tiles.
fn tiles(mut mask: u32, out: &mut String) {
    if mask == 0xff {
        return out.push_str("za");
    }
    let mut first = true;
    for (count, set, size) in [(2, 0x55, 'h'), (4, 0x11, 's'), (8, 1, 'd')] {
        for tile in 0..count {
            let bits = set << tile;
            if mask & bits == bits {
                mask &= !bits;
                let _ = write!(out, "{}za{tile}.{size}", if first { "" } else { ", " });
                first = false;
            }
        }
    }
}
