//! The words in braces of the tables.
use super::*;
use std::mem::take;

const SHIFTS: [&str; 4] = ["lsl", "lsr", "asr", "ror"];
const FLOATS: [&str; 4] = ["", "f16", "f32", "f64"];

/// Puts what a word stands for, or gives None if the instruction is not defined.
pub fn write(at: &At, word: &str, out: &mut Out) -> Option<()> {
    if let Some(rest) = word.strip_prefix('?') {
        let (field, choices) = rest.split_once(':')?;
        let choice = choices.split('|').nth(at.field(field) as usize)?;
        match choice.split_once('@') {
            _ if choice == "!" => return None,
            Some((before, _)) => {
                out.put(before);
                out.put(at.register(at.field("t") + 1));
            }
            None => out.put(choice),
        }
        return Some(());
    }
    if let Some((code, spec)) = word.split_once(':') {
        let value = at.sum(spec)?;
        match code {
            "r" => out.put(at.register(value)),
            "d" => write!(out.text, "{value}").ok()?,
            "n" => out.plain(value as i32),
            "i" => out.number(value as i32),
            "x4" => write!(out.text, "0x{value:04x}").ok()?,
            "x8" => write!(out.text, "0x{value:08x}").ok()?,
            "z" if value == 0 => {}
            "z" => write!(out.text, ", lsl #{value}").ok()?,
            "e" if value == 0 => {}
            "e" => write!(out.text, ", #{value}").ok()?,
            "o" if value == 0 => {}
            "o" if at.row.text.contains("[{r:n}{o:i}]") && at.is("n") && at.field("n") == 15 => {
                write!(out.text, ", #{value}").ok()?;
                out.near = Some(at.base().wrapping_add(value.into()));
            }
            "o" => {
                out.put(", ");
                out.number(value as i32)
            }
            _ => {
                let (letter, more) = spec.split_at(1);
                let more: u32 = more.trim_start_matches('+').parse().unwrap_or(0);
                let high = letter.to_ascii_uppercase();
                let (four, one) = (at.field(letter), at.field(&high));
                let (single, double) = (four << 1 | one, one << 4 | four);
                match (code, at.field("z"), at.field("Q")) {
                    ("S", ..) | ("F", 1 | 2, _) => write!(out.text, "s{}", single + more).ok()?,
                    ("Q", ..) | ("V", _, 1) => quad(double, out)?,
                    _ => write!(out.text, "d{double}").ok()?,
                }
            }
        }
        return Some(());
    }
    // The fields that have the same letter in every row that uses them.
    let f = |letters: &str| at.field(letters);
    let (n, i) = (f("n"), f("i"));
    let rn = at.register(n);
    let up = at.is("u");
    let amount = |kind: u32, by: u32| match (kind, by) {
        (1 | 2, 0) => 32,
        _ => by,
    };
    match word {
        "c" => out.put(match at.block {
            Some(14) => "al",
            Some(condition) => CONDITIONS[usize::from(condition & 15)],
            None if at.row.runs.iter().any(|r| r.0 == b'c') => CONDITIONS[f("c") as usize],
            None => "",
        }),
        "s" => out.put(if at.is("s") { "s" } else { "" }),
        "S" => out.put(if at.block.is_none() { "s" } else { "" }),

        // Numbers and shifted registers.
        "amount" => {
            let by = f(if at.thumb { "ij" } else { "i" });
            write!(out.text, "#{}", amount(f("t"), by)).ok()?
        }
        "shifted" => shifted(at, f("t"), i, out),
        "wide" => shifted(at, if at.is("t") { f("t") } else { 0 }, f("ij"), out),
        "byreg" => {
            let (kind, by) = (SHIFTS[f("t") as usize & 3], at.register(i));
            out.put(at.register(f("m")));
            write!(out.text, ", {kind} {by}").ok()?
        }
        "imm12" => {
            let (value, turn) = (i & 255, (i >> 8) * 2);
            let number = value.rotate_right(turn);
            // The encoding with the least rotation is the one that has no second number.
            let least = (0..16).find(|r| number.rotate_left(r * 2) < 256)?;
            let start = out.text.len();
            out.number(number as i32);
            if least * 2 != turn {
                out.text.truncate(start);
                write!(out.text, "#{value}, {turn}").ok()?
            }
        }
        "timm" => {
            let code = f("kij");
            let low = code & 255;
            let value = match code >> 8 {
                0 => low,
                1 => low << 16 | low,
                2 => low << 24 | low << 8,
                3 => low * 0x0101_0101,
                _ => (low | 128).rotate_right(code >> 7),
            };
            write!(out.text, "#{value}").ok()?;
            if value > 32 {
                out.comment = Some(value)
            }
        }
        "tb" => {
            let by = f(if at.thumb { "ij" } else { "i" });
            write!(out.text, ", asr #{}", amount(2, by)).ok()?
        }
        "mode" => out.put(match (at.is("p"), up) {
            (false, false) => "da",
            // A plain load or store goes without a word for this.
            (false, true) if at.is("l") || !at.is("w") && !at.is("s") => "",
            (false, true) => "ia",
            (true, false) => "db",
            (true, true) => "ib",
        }),
        "sp" => out.put(at.register(13)),
        "back" => out.put(if at.is("w") { "!" } else { "" }),
        "old" if f("d") == 15 => out.last = " p-variant is OBSOLETE",
        "old" => {}
        "cp" => match f("k") {
            // These are for floating point.
            9..=11 if at.word >> 28 != 15 => return None,
            number => write!(out.text, "{number}").ok()?,
        },
        "field" => {
            let low = if at.thumb { f("ij") } else { f("l") };
            match (f("h") + 1).checked_sub(low) {
                Some(width @ 1..) => write!(out.text, "#{low}, #{width}").ok()?,
                _ => write!(out.text, "(invalid: {low}:{})", f("h")).ok()?,
            }
        }
        "sat" => {
            let by = if at.thumb { f("ij") } else { i };
            match (at.is("t"), by) {
                (false, 0) => {}
                (false, by) => write!(out.text, ", lsl #{by}").ok()?,
                (true, by) => write!(out.text, ", asr #{}", amount(2, by)).ok()?,
            }
        }

        // Addresses.
        "mem12" | "memw" => {
            let pre = word == "mem12" || at.is("p");
            return indexed(at, i, up, pre, word == "memw" && at.is("w"), out);
        }
        "mem8" => return indexed(at, f("ij"), up, at.is("p"), at.is("w"), out),
        "post8" => return indexed(at, f("ij"), up, false, false, out),
        "post12" => return indexed(at, i, up, false, false, out),
        "memd" => {
            let (value, pre) = (i * 4, at.is("p"));
            if !pre && !at.is("w") {
                return None;
            }
            offset(rn, value, up, pre, at.is("w"), out);
            if n == 15 && pre && !at.is("w") {
                let by = i64::from(value) * if up { 1 } else { -1 };
                out.near = Some(at.base().wrapping_add(by as u64))
            }
            if value > 32 {
                out.comment = Some(value)
            }
        }
        "memp" => {
            let (pre, back) = (at.is("p"), at.is("w"));
            if !pre && !back || pre && up && !back {
                return None;
            }
            match (pre, up, i) {
                (true, true, 0) => write!(out.text, "[{rn}]!").ok()?,
                _ => offset(rn, i, up, pre, back, out),
            }
        }
        "memc" => {
            let (value, pre, back) = (i * 4, at.is("p"), at.is("w"));
            if !pre && !back {
                write!(out.text, "[{rn}], {{").ok()?;
                out.plain(i as i32);
                out.put("}");
                return Some(());
            }
            return indexed(at, value, up, pre, back, out);
        }
        "memv" => {
            let value = i * if f("z") == 1 { 2 } else { 4 };
            return indexed(at, value, up, true, false, out);
        }
        "memr" | "memh" | "memm" | "postr" | "postm" => {
            let pre = word == "memr" || word.starts_with("mem") && at.is("p");
            let back = pre && word != "memr" && at.is("w");
            let sign = if up { "" } else { "-" };
            write!(out.text, "[{rn}{}, {sign}", if pre { "" } else { "]" }).ok()?;
            match word {
                "memh" | "postr" => out.put(at.register(f("m"))),
                "memm" | "postm" => shifted(at, f("q"), i, out),
                _ => shifted(at, f("t"), i, out),
            }
            out.put(if pre { "]" } else { "" });
            out.put(if back { "!" } else { "" });
        }
        "lit8" | "adr8" => {
            let target = at.base().wrapping_add(u64::from(i) * 4);
            write!(out.text, "#{}", i * 4).ok()?;
            if word == "lit8" {
                out.put("]\t@ (");
            } else {
                write!(out.text, "\t@ (adr {}, ", at.register(f("d"))).ok()?;
            }
            out.note(target);
            out.put(")");
        }
        "lit12" => return indexed(at, i, up, true, false, out),
        "adr12" => out.number(f("kij") as i32),
        "target" => return target(at, out),

        // Lists of registers.
        "list" | "list14" | "list15" => {
            let more = match word {
                "list14" => f("g") << 14,
                "list15" => f("g") << 15,
                _ => f("g"),
            };
            let list = f("G") | more;
            let mut before = "{";
            for n in (0..16).filter(|n| list >> n & 1 != 0) {
                out.put(before);
                out.put(at.register(n));
                before = ", ";
            }
            out.put(if list == 0 { "{}" } else { "}" })
        }
        "once" => out.put(if f("G") >> n & 1 == 0 { "!" } else { "" }),

        // Names of the system's things.
        "psr" => {
            let name = if at.is("s") { "SPSR_" } else { "CPSR_" };
            out.put(name);
            for (bit, letter) in [(3, 'f'), (2, 's'), (1, 'x'), (0, 'c')] {
                if f("m") >> bit & 1 != 0 {
                    out.text.push(letter)
                }
            }
        }
        "banked" => return banked(at, &mut out.text),
        "special" => out.put(special(f("s"))?),
        "system" => match f("k") {
            0 => out.put("fpsid"),
            1 => out.put("fpscr"),
            5 => out.put("mvfr2"),
            6 => out.put("mvfr1"),
            7 => out.put("mvfr0"),
            8 => out.put("fpexc"),
            9 => (out.last, out.text) = (" Impl def", take(&mut out.text) + "fpinst"),
            10 => (out.last, out.text) = (" Impl def", take(&mut out.text) + "fpinst2"),
            other => write!(out.text, "<impl def {other:#x}>").ok()?,
        },
        "flagsreg" => match f("t") {
            15 => out.put("APSR_nzcv"),
            t => out.put(at.register(t)),
        },
        "flags" => {
            for flag in ["a", "i", "f"] {
                out.put(if at.is(flag) { flag } else { "" })
            }
        }
        "barrier" => match f("o") {
            15 => out.put("sy"),
            14 => out.put("st"),
            13 => out.put("ld"),
            11 => out.put("ish"),
            10 => out.put("ishst"),
            9 => out.put("ishld"),
            7 => out.put("un"),
            6 => out.put("unst"),
            5 => out.put("nshld"),
            3 => out.put("osh"),
            2 => out.put("oshst"),
            1 => out.put("oshld"),
            other => write!(out.text, "#{other}").ok()?,
        },
        "it" => {
            let (first, mask) = (f("c"), f("x"));
            for bit in (mask.trailing_zeros() + 1..4).rev() {
                let same = mask >> bit & 1 == first & 1;
                out.put(if same { "t" } else { "e" })
            }
            let name = match first {
                14 => "al",
                15 => return None,
                _ => CONDITIONS[first as usize],
            };
            write!(out.text, "\t{name}").ok()?
        }
        _ => return vector(at, word, out),
    }
    Some(())
}

fn quad(double: u32, out: &mut Out) -> Option<()> {
    if double & 1 != 0 {
        return None;
    }
    write!(out.text, "q{}", double / 2).ok()
}

/// A register and its shift by a constant.
fn shifted(at: &At, kind: u32, by: u32, out: &mut Out) {
    out.put(at.register(at.field("m")));
    let name = SHIFTS[kind as usize & 3];
    let _ = match (kind, by) {
        (0, 0) => Ok(()),
        (3, 0) => write!(out.text, ", rrx"),
        (_, 0) => write!(out.text, ", {name} #32"),
        _ => write!(out.text, ", {name} #{by}"),
    };
}

/// "[r1, #-4]!" or "[r1], #-4".
fn offset(base: &str, value: u32, up: bool, pre: bool, back: bool, out: &mut Out) {
    let sign = if up { "" } else { "-" };
    let _ = match (pre, back) {
        (true, false) if value == 0 && up => write!(out.text, "[{base}]"),
        (true, _) => {
            let mark = if back { "!" } else { "" };
            write!(out.text, "[{base}, #{sign}{value}]{mark}")
        }
        _ => write!(out.text, "[{base}], #{sign}{value}"),
    };
}

/// An address made from the register of field n and a constant, with the address itself
/// in a comment if it depends on where the instruction is.
fn indexed(at: &At, value: u32, up: bool, pre: bool, back: bool, out: &mut Out) -> Option<()> {
    let n = at.field("n");
    let literal = n == 15 || at.row.text.contains("{lit12}");
    // The loads and stores of A32 itself always say "pc".
    let plain = !at.thumb && at.word >> 25 & 7 != 6;
    let base = if literal && plain {
        "pc"
    } else {
        at.register(if literal { 15 } else { n })
    };
    offset(base, value, up, pre, back, out);
    let signed = if up { value as i32 } else { -(value as i32) };
    if literal {
        let from = at.base();
        let by = if pre { i64::from(signed) as u64 } else { 0 };
        out.near = Some(from.wrapping_add(by));
    } else if !(-16..=32).contains(&signed) {
        out.comment = Some(signed as u32)
    }
    Some(())
}

/// Where a branch goes.
fn target(at: &At, out: &mut Out) -> Option<()> {
    let f = |letters: &str| at.field(letters);
    let signed = |value: u32, bits: u32| i64::from((value << (32 - bits)) as i32 >> (32 - bits));
    let text = at.row.text;
    let kind = match text {
        _ if text.starts_with("bl") => BranchKind::Call,
        _ if text.starts_with("b{?") || text.starts_with("cb") => BranchKind::Conditional,
        _ => BranchKind::Jump,
    };
    let (from, by) = if !at.thumb {
        (at.ahead(), signed(f("i"), 24) * 4 + i64::from(f("h")) * 2)
    } else if at.word >> 16 == 0 {
        let by = match text {
            _ if text.starts_with("cb") => i64::from(f("i")) * 2,
            _ if text.starts_with("b{?") => signed(f("i"), 8) * 2,
            _ => signed(f("i"), 11) * 2,
        };
        (at.ahead(), by)
    } else if text.starts_with("b{?") {
        (at.ahead(), signed(f("sKJij"), 20) * 2)
    } else {
        let (s, far) = (f("s"), f("JK") ^ if f("s") == 0 { 3 } else { 0 });
        let blx = text.starts_with("blx");
        let low = if blx { f("j") << 1 } else { f("j") };
        let from = if blx { at.base() } else { at.ahead() };
        let by = signed(s << 23 | far << 21 | f("i") << 11 | low, 24) * 2;
        (from, by)
    };
    out.address(from.wrapping_add(by as u64), kind);
    Some(())
}

/// The registers of other modes that MRS and MSR reach.
fn banked(at: &At, text: &mut String) -> Option<()> {
    let mut out = |name: std::fmt::Arguments| text.write_fmt(name).ok();
    let (code, low) = if at.thumb {
        (
            at.word >> 4 & 1,
            at.word >> if at.word >> 21 & 1 == 1 { 16 } else { 8 } & 15,
        )
    } else {
        (at.word >> 8 & 1, at.word >> 16 & 15)
    };
    let modes = [
        "irq", "irq", "svc", "svc", "abt", "abt", "und", "und", "", "", "", "", "mon", "mon",
        "hyp", "hyp",
    ];
    let mode = Some(modes[low as usize]).filter(|m| code == 1 && !m.is_empty());
    if at.is("r") {
        return match (mode, low) {
            (None, 14) if code == 0 => out(format_args!("SPSR_fiq")),
            (Some(mode), _) if low & 1 == 0 => out(format_args!("SPSR_{mode}")),
            _ => None,
        };
    }
    match (code, mode, low) {
        (0, _, 0..=4) => out(format_args!("R{}_usr", low + 8)),
        (0, _, 5) => out(format_args!("SP_usr")),
        (0, _, 6) => out(format_args!("LR_usr")),
        (0, _, 8..=12) => out(format_args!("R{low}_fiq")),
        (0, _, 13) => out(format_args!("SP_fiq")),
        (0, _, 14) => out(format_args!("LR_fiq")),
        (_, Some(mode), 14) => out(format_args!("ELR_{mode}")),
        (_, Some(mode), _) if low & 1 == 0 => out(format_args!("LR_{mode}")),
        (_, Some(mode), _) => out(format_args!("SP_{mode}")),
        _ => None,
    }
}

/// The special registers of the M profile.
fn special(code: u32) -> Option<&'static str> {
    Some(match code {
        0 => "APSR",
        1 => "IAPSR",
        2 => "EAPSR",
        3 => "PSR",
        5 => "IPSR",
        6 => "EPSR",
        7 => "IEPSR",
        8 => "MSP",
        9 => "PSP",
        10 => "MSPLIM",
        11 => "PSPLIM",
        16 => "PRIMASK",
        17 => "BASEPRI",
        18 => "BASEPRI_MAX",
        19 => "FAULTMASK",
        20 => "CONTROL",
        0x20..=0x27 | 0xa0..=0xa7 => {
            const KEYS: [&str; 16] = [
                "PAC_KEY_P_0",
                "PAC_KEY_P_1",
                "PAC_KEY_P_2",
                "PAC_KEY_P_3",
                "PAC_KEY_U_0",
                "PAC_KEY_U_1",
                "PAC_KEY_U_2",
                "PAC_KEY_U_3",
                "PAC_KEY_P_0_NS",
                "PAC_KEY_P_1_NS",
                "PAC_KEY_P_2_NS",
                "PAC_KEY_P_3_NS",
                "PAC_KEY_U_0_NS",
                "PAC_KEY_U_1_NS",
                "PAC_KEY_U_2_NS",
                "PAC_KEY_U_3_NS",
            ];
            KEYS[((code >> 7 & 1) << 3 | code & 7) as usize]
        }
        0x88 => "MSP_NS",
        0x89 => "PSP_NS",
        0x8a => "MSPLIM_NS",
        0x8b => "PSPLIM_NS",
        0x90 => "PRIMASK_NS",
        0x91 => "BASEPRI_NS",
        0x93 => "FAULTMASK_NS",
        0x94 => "CONTROL_NS",
        0x98 => "SP_NS",
        _ => return None,
    })
}

/// The words of VFP and Advanced SIMD.
fn vector(at: &At, word: &str, out: &mut Out) -> Option<()> {
    let f = |letters: &str| at.field(letters);
    let (d, i, z) = (f("Dd"), f("i"), f("z"));
    // The size of the elements that a shift is for, from the highest bit of its number.
    let element = || {
        if at.is("L") {
            return Some(64);
        }
        i.checked_ilog2().filter(|top| *top > 2).map(|top| 1 << top)
    };
    match word {
        "u" => out.put(if at.is("U") { "u" } else { "s" }),
        "e" => write!(out.text, "{}", 8 << z).ok()?,
        "h" => out.put(if z == 0 { "f32" } else { "f16" }),
        "f" => out.put(Some(FLOATS[z as usize]).filter(|f| !f.is_empty())?),
        "w" => write!(out.text, "{}", element()?).ok()?,
        "ww" => write!(out.text, "{}", element()? * 2).ok()?,
        "right" => {
            let size: u32 = element()?;
            let by = if size == 64 { 64 - i } else { 2 * size - i };
            write!(out.text, "{by}").ok()?
        }
        "first" if i > 7 && !at.is("Q") => return None,
        "first" => write!(out.text, "{i}").ok()?,
        "left" => {
            let size: u32 = element()?;
            out.number(if size == 64 { i } else { i - size } as i32)
        }
        "element" => {
            let (m, high) = (f("m"), f("M"));
            match z {
                1 => write!(out.text, "d{}[{}]", m & 7, high << 1 | m >> 3).ok()?,
                2 => write!(out.text, "d{m}[{high}]").ok()?,
                _ => return None,
            }
        }
        "table" => {
            let first = f("Nn");
            match f("l") {
                0 => write!(out.text, "{{d{first}}}").ok()?,
                more => write!(out.text, "{{d{first}-d{}}}", first + more).ok()?,
            }
        }
        "cmp0" => {
            let float = at.is("f");
            let name = ["vcgt", "vcge", "vceq", "vcle", "vclt", "", "vabs", "vneg"];
            let which = f("ox") as usize;
            let name = Some(name[which]).filter(|n| !n.is_empty())?;
            let kind = match (float, name) {
                (true, _) => "f",
                (_, "vceq") => "i",
                _ => "s",
            };
            if z == 3 || float && z == 0 {
                return None;
            }
            out.put(name);
            write(at, "c", out)?;
            write!(out.text, ".{kind}{}\t", 8 << z).ok()?;
            write(at, "V:d", out)?;
            out.put(", ");
            write(at, "V:m", out)?;
            out.put(if which < 5 { ", #0" } else { "" })
        }
        "fmll" | "fmle" => {
            let (n, m) = (f("nN"), f("m"));
            if at.is("Q") {
                quad(d, out)?;
                write!(out.text, ", d{}, ", f("Nn")).ok()?;
                match word {
                    "fmll" => write!(out.text, "d{}", f("Mm")).ok()?,
                    _ => write!(out.text, "d{}[{}]", m & 7, f("M") << 1 | m >> 3).ok()?,
                }
            } else {
                write!(out.text, "d{d}, s{n}, ").ok()?;
                match word {
                    "fmll" => write!(out.text, "s{}", f("mM")).ok()?,
                    _ => write!(out.text, "s{}[{}]", (m & 7) << 1 | f("M"), m >> 3).ok()?,
                }
            }
        }
        "float" => {
            // One bit of sign, three of exponent, and four of fraction.
            let code = f("ij") as i32;
            let value = (16 + (code & 15)) as f32 / 16.0;
            let power = ((code >> 4 & 7) ^ 4) - 3;
            let value = value * (power as f32).exp2() * if code & 128 != 0 { -1.0 } else { 1.0 };
            let places = match value {
                _ if (value * 10.0).fract() == 0.0 => 1,
                _ if (value * 1000.0).fract() == 0.0 => 3,
                _ => 7,
            };
            let bits = value.to_bits();
            let sign = if value < 0.0 { '-' } else { ' ' };
            let size = value.abs();
            write!(out.text, "#{code}\t@ {bits:#010x} {sign}{size:.places$}").ok()?
        }
        "fixed" => {
            let size = if at.is("x") { 32 } else { 16 };
            let places = u32::checked_sub(size, f("ij"))?;
            let whole = format!("{}{size}", if at.is("u") { "u" } else { "s" });
            let real = Some(FLOATS[z as usize]).filter(|f| !f.is_empty())?;
            let (to, from) = if at.is("o") {
                (&*whole, real)
            } else {
                (real, &*whole)
            };
            write!(out.text, "{to}.{from}\t").ok()?;
            write(at, "F:d", out)?;
            out.put(", ");
            write(at, "F:d", out)?;
            write!(out.text, ", #{places}").ok()?
        }
        "modimm" => return constant(at, out),
        "vldm" => return several(at, out),
        "multi" | "one" | "all" => return elements(at, word, out),
        _ => return None,
    }
    Some(())
}

/// VMOV, VMVN, VORR, and VBIC with a constant for each element.
fn constant(at: &At, out: &mut Out) -> Option<()> {
    let f = |letters: &str| at.field(letters);
    let (a, k, inverse) = (f("a"), f("k"), at.is("o"));
    let modify = k < 12 && k & 1 == 1;
    let name = match (modify, inverse && k != 14) {
        (true, false) => "vorr",
        (true, true) => "vbic",
        (false, false) => "vmov",
        (false, true) => "vmvn",
    };
    let (size, value) = match k {
        0..=7 => (32, a << (k / 2 * 8)),
        8..=11 => (16, a << (k / 2 % 2 * 8)),
        12 => (32, a << 8 | 0xff),
        13 => (32, a << 16 | 0xffff),
        14 if inverse => (64, 0),
        14 => (8, a),
        _ if inverse => return None,
        _ => (0, 0),
    };
    out.put(name);
    write(at, "c", out)?;
    match size {
        0 => out.put(".f32\t"),
        _ => write!(out.text, ".i{size}\t").ok()?,
    }
    write(at, "V:d", out)?;
    out.put(", ");
    match size {
        0 => {
            let sign = (a & 128) << 24;
            let exponent = if a & 64 != 0 {
                0x3e00_0000
            } else {
                0x4000_0000
            };
            let value = f32::from_bits(sign | exponent | (a & 63) << 19);
            write!(out.text, "#{value}\t@ {:#010x}", value.to_bits()).ok()?
        }
        64 => {
            let mask = (0..8).fold(0u64, |mask, bit| {
                mask | u64::from(a >> bit & 1) * 0xff << (bit * 8)
            });
            write!(out.text, "#0x{mask:016x}").ok()?
        }
        _ => {
            let digits = size / 4;
            write!(out.text, "#{}\t@ 0x{value:0digits$x}", value as i32).ok()?
        }
    }
    Some(())
}

/// VLDM and VSTM, VPUSH and VPOP.
fn several(at: &At, out: &mut Out) -> Option<()> {
    let f = |letters: &str| at.field(letters);
    let (load, back) = (at.is("l"), at.is("w"));
    let after = match (at.is("p"), at.is("u")) {
        (false, true) => true,
        (true, false) if back => false,
        _ => return None,
    };
    let (double, count) = (at.is("z"), f("i"));
    let old = double && count & 1 == 1;
    let (letter, first, count) = if double {
        ("d", f("Dd"), count / 2)
    } else {
        ("s", f("dD"), count)
    };
    let last = (first + count).checked_sub(1).filter(|_| count > 0)?;
    if last > 31 {
        return None;
    }
    let stack = f("n") == 13 && back && after == load && !old;
    let name = if load { "ld" } else { "st" };
    if stack {
        out.put(if load { "vpop" } else { "vpush" })
    } else {
        let (start, end) = if old { ("f", "x") } else { ("v", "") };
        let mode = if after { "ia" } else { "db" };
        write!(out.text, "{start}{name}m{mode}{end}").ok()?
    }
    write(at, "c", out)?;
    out.put("\t");
    if !stack {
        let mark = if back { "!" } else { "" };
        write!(out.text, "{}{mark}, ", at.register(f("n"))).ok()?;
    }
    match last - first {
        0 => write!(out.text, "{{{letter}{first}}}").ok()?,
        _ => write!(out.text, "{{{letter}{first}-{letter}{last}}}").ok()?,
    }
    if old {
        out.last = " Deprecated"
    }
    Some(())
}

/// VLDn and VSTn: which vectors or elements, and where they are.
fn elements(at: &At, word: &str, out: &mut Out) -> Option<()> {
    let f = |letters: &str| at.field(letters);
    let (first, z, a) = (f("Dd"), f("z"), f("a"));
    let mut size = 8 << z;
    // How many structures' parts there are, and how the vectors follow each other.
    let (kind, count, step, mark, align);
    match word {
        "multi" => {
            (kind, count, step) = match f("t") {
                0 => (4, 4, 1),
                1 => (4, 4, 2),
                2 => (1, 4, 1),
                3 => (2, 4, 1),
                4 => (3, 3, 1),
                5 => (3, 3, 2),
                6 => (1, 3, 1),
                7 => (1, 1, 1),
                8 => (2, 2, 1),
                9 => (2, 2, 2),
                10 => (1, 2, 1),
                _ => return None,
            };
            if z == 3 && kind != 1 {
                return None;
            }
            mark = String::new();
            align = [0, 64, 128, 256][a as usize];
        }
        "all" => {
            kind = f("h") + 1;
            let more = at.is("T");
            (count, step) = match kind {
                1 => (1 + u32::from(more), 1),
                _ => (kind, 1 + u32::from(more)),
            };
            align = match (kind, z, a) {
                (4, 3, 1) => {
                    size = 32;
                    128
                }
                (_, 3, _) | (3, _, 1) | (1, 0, 1) => return None,
                (_, _, 0) => 0,
                (1, ..) => size,
                (2, ..) => size * 2,
                (_, 2, _) => 64,
                _ => size * 4,
            };
            mark = "[]".to_string();
        }
        _ => {
            kind = f("h") + 1;
            count = kind;
            let x = f("x");
            let (low, wide) = (x & 1, x >> z & 1);
            step = if z > 0 && kind > 1 && wide == 1 { 2 } else { 1 };
            mark = format!("[{}]", x >> (z + 1));
            align = match (kind, z, x & 3) {
                (_, 3, _) => return None,
                (1, 0, _) if low == 1 => return None,
                (1, 1, 2 | 3) => return None,
                (1, 2, _) if x & 4 != 0 || !matches!(x & 3, 0 | 3) => return None,
                (3, 2, 1..) => return None,
                (3, _, _) if low == 1 => return None,
                (2, 2, 2 | 3) | (4, 2, 3) => return None,
                (1, 1, 1) => 16,
                (1, 2, 3) => 32,
                (4, 2, 1) => 64,
                (4, 2, 2) => 128,
                (_, _, 0 | 2) => 0,
                _ => size * kind,
            };
        }
    }
    write!(out.text, "{kind}").ok()?;
    write(at, "c", out)?;
    write!(out.text, ".{size}\t{{").ok()?;
    let last = first + (count - 1) * step;
    if word != "one" && step == 1 && count > 1 {
        write!(out.text, "d{first}{mark}-d{last}{mark}").ok()?
    } else {
        for n in 0..count {
            let comma = if n == 0 { "" } else { "," };
            write!(out.text, "{comma}d{}{mark}", first + n * step).ok()?
        }
    }
    write!(out.text, "}}, [{}", at.register(f("n"))).ok()?;
    if align != 0 {
        write!(out.text, " :{align}").ok()?
    }
    out.put("]");
    match f("k") {
        15 => {}
        13 => out.put("!"),
        k => write!(out.text, ", {}", at.register(k)).ok()?,
    }
    Some(())
}
