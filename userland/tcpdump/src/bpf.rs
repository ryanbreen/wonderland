//! Classic BPF, as bpf(4) and the kernel's networking/filter document describe it: its
//! instructions, the program that runs them over a packet, and the three ways to print them.
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Insn {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}
impl Insn {
    pub const fn new(code: u16, k: u32) -> Self {
        Insn {
            code,
            jt: 0,
            jf: 0,
            k,
        }
    }
}

// The class of an instruction.
pub const LD: u16 = 0;
pub const LDX: u16 = 1;
pub const ST: u16 = 2;
pub const STX: u16 = 3;
pub const ALU: u16 = 4;
pub const JMP: u16 = 5;
pub const RET: u16 = 6;
pub const MISC: u16 = 7;
// How much to load, and from where.
pub const W: u16 = 0;
pub const H: u16 = 0x08;
pub const B: u16 = 0x10;
pub const IMM: u16 = 0;
pub const ABS: u16 = 0x20;
pub const IND: u16 = 0x40;
pub const MEM: u16 = 0x60;
pub const LEN: u16 = 0x80;
pub const MSH: u16 = 0xa0;
// Jumps. The operand is a number, or the register X.
pub const JA: u16 = 0;
pub const JEQ: u16 = 0x10;
pub const JGT: u16 = 0x20;
pub const JGE: u16 = 0x30;
pub const JSET: u16 = 0x40;
pub const X: u16 = 0x08;
pub const TAX: u16 = 0;
pub const TXA: u16 = 0x80;
pub const NEG: u16 = 0x80;

/// The places that a program can keep numbers in.
pub const PLACES: usize = 16;

/// Linux answers loads from here on with what it knows of a packet, and its bytes do not say.
pub const SYSTEM: u32 = 0xffff_f000;

/// What the system said of a packet from an interface.
#[derive(Default)]
pub struct About {
    pub protocol: u16,
    pub kind: u8,
    pub interface: u32,
}
impl About {
    fn value(&self, k: u32) -> Option<u32> {
        match k - SYSTEM {
            0 => Some(self.protocol.into()),
            4 => Some(self.kind.into()),
            8 => Some(self.interface),
            _ => None,
        }
    }
}

/// What a program says about a packet: how many of its bytes to take, and none for a packet that
/// does not match. `length` is what the packet had on the wire. A load from beyond the bytes that
/// are there ends the program, and so does a division by zero: the packet does not match.
pub fn run(program: &[Insn], packet: &[u8], length: u32, about: &About) -> u32 {
    let mut a = 0u32;
    let mut x = 0u32;
    let mut places = [0u32; PLACES];
    let mut at = 0usize;
    let word = |k: u32| -> Option<u32> {
        let k = k as usize;
        let d = packet.get(k..k.checked_add(4)?)?;
        Some(u32::from_be_bytes([d[0], d[1], d[2], d[3]]))
    };
    let half = |k: u32| -> Option<u32> {
        let k = k as usize;
        let d = packet.get(k..k.checked_add(2)?)?;
        Some(u32::from(d[0]) << 8 | u32::from(d[1]))
    };
    let byte = |k: u32| -> Option<u32> { packet.get(k as usize).map(|b| u32::from(*b)) };
    macro_rules! load {
        ($from:expr) => {
            match $from {
                Some(value) => value,
                None => return 0,
            }
        };
    }
    while let Some(&Insn { code, jt, jf, k }) = program.get(at) {
        at += 1;
        let mut jump = |yes: bool| at += usize::from(if yes { jt } else { jf });
        // The numbers are the sums of the parts above.
        match code {
            0x20 | 0x28 | 0x30 if k >= SYSTEM => a = load!(about.value(k)),
            0x20 => a = load!(word(k)),
            0x28 => a = load!(half(k)),
            0x30 => a = load!(byte(k)),
            0x40 => a = load!(word(x.wrapping_add(k))),
            0x48 => a = load!(half(x.wrapping_add(k))),
            0x50 => a = load!(byte(x.wrapping_add(k))),
            0x80 => a = length,
            0x00 => a = k,
            0x60 => a = places[k as usize % PLACES],
            0x81 => x = length,
            0x01 => x = k,
            0x61 => x = places[k as usize % PLACES],
            0xb1 => x = (load!(byte(k)) & 15) * 4,
            0x02 => places[k as usize % PLACES] = a,
            0x03 => places[k as usize % PLACES] = x,
            0x15 => jump(a == k),
            0x25 => jump(a > k),
            0x35 => jump(a >= k),
            0x45 => jump(a & k != 0),
            0x1d => jump(a == x),
            0x2d => jump(a > x),
            0x3d => jump(a >= x),
            0x4d => jump(a & x != 0),
            // Back as well as on: only `protochain` goes back, always with a greater X.
            0x05 => at = at.wrapping_add_signed(k as i32 as isize),
            0x06 => return k,
            0x16 => return a,
            0x07 => x = a,
            0x87 => a = x,
            0x84 => a = a.wrapping_neg(),
            _ if code & 7 == ALU => {
                let by = if code & X != 0 { x } else { k };
                a = load!(alu(code & 0xf0, a, by));
            }
            _ => return 0,
        }
    }
    0
}

/// `None` for a division by zero.
pub fn alu(op: u16, a: u32, by: u32) -> Option<u32> {
    Some(match op {
        0x00 => a.wrapping_add(by),
        0x10 => a.wrapping_sub(by),
        0x20 => a.wrapping_mul(by),
        0x30 => a.checked_div(by)?,
        0x40 => a | by,
        0x50 => a & by,
        0x60 => a.checked_shl(by).unwrap_or(0),
        0x70 => a.checked_shr(by).unwrap_or(0),
        0x90 => a.checked_rem(by)?,
        0xa0 => a ^ by,
        _ => return None,
    })
}

/// The program as -d prints it.
pub fn listing(program: &[Insn]) -> String {
    let mut text = String::new();
    for (at, insn) in program.iter().enumerate() {
        let (name, operand) = words(insn, at);
        let _ = write!(text, "({at:03}) {name:<8} ");
        if insn.code & 7 == JMP && insn.code & 0xf0 != JA {
            let next = at + 1;
            let _ = write!(
                text,
                "{operand:<16} jt {}\tjf {}",
                next + usize::from(insn.jt),
                next + usize::from(insn.jf)
            );
        } else {
            text.push_str(&operand);
        }
        text.push('\n');
    }
    text
}

fn words(insn: &Insn, at: usize) -> (&'static str, String) {
    let k = insn.k;
    let size = match insn.code & 0x18 {
        H => "ldh",
        B => "ldb",
        _ => "ld",
    };
    let with = |decimal: bool| match (insn.code & X != 0, decimal) {
        (true, _) => "x".to_string(),
        (_, true) => format!("#{k}"),
        _ => format!("#0x{k:x}"),
    };
    match insn.code & 7 {
        LD => match insn.code & 0xe0 {
            ABS => (
                size,
                match k.wrapping_sub(SYSTEM) {
                    0 => "[proto]".into(),
                    4 => "[type]".into(),
                    8 => "[ifidx]".into(),
                    44 => "[vlan_tci]".into(),
                    48 => "[vlanp]".into(),
                    _ => format!("[{}]", k as i32),
                },
            ),
            IND => (size, format!("[x + {}]", k as i32)),
            LEN => ("ld", "#pktlen".into()),
            MEM => ("ld", format!("M[{k}]")),
            _ => ("ld", format!("#0x{k:x}")),
        },
        LDX => match insn.code & 0xe0 {
            MSH => ("ldxb", format!("4*([{}]&0xf)", k as i32)),
            LEN => ("ldx", "#pktlen".into()),
            MEM => ("ldx", format!("M[{k}]")),
            _ => ("ldx", format!("#0x{k:x}")),
        },
        ST => ("st", format!("M[{k}]")),
        STX => ("stx", format!("M[{k}]")),
        ALU => match insn.code & 0xf0 {
            0x00 => ("add", with(true)),
            0x10 => ("sub", with(true)),
            0x20 => ("mul", with(true)),
            0x30 => ("div", with(true)),
            0x40 => ("or", with(false)),
            0x50 => ("and", with(false)),
            0x60 => ("lsh", with(true)),
            0x70 => ("rsh", with(true)),
            0x90 => ("mod", with(true)),
            0xa0 => ("xor", with(false)),
            _ => ("neg", String::new()),
        },
        JMP => match insn.code & 0xf0 {
            JA => ("ja", (at as u32 + 1).wrapping_add(k).to_string()),
            JGT => ("jgt", with(false)),
            JGE => ("jge", with(false)),
            JSET => ("jset", with(false)),
            _ => ("jeq", with(false)),
        },
        RET => ("ret", format!("#{k}")),
        _ => (
            if insn.code & 0xf8 == TXA {
                "txa"
            } else {
                "tax"
            },
            String::new(),
        ),
    }
}

/// The program as -dd prints it, for a program in C.
pub fn fragment(program: &[Insn]) -> String {
    let mut text = String::new();
    for Insn { code, jt, jf, k } in program {
        let _ = writeln!(text, "{{ 0x{code:x}, {jt}, {jf}, 0x{k:08x} }},");
    }
    text
}

/// The program as -ddd prints it: in plain numbers, after a line with how many there are.
pub fn numbers(program: &[Insn]) -> String {
    let mut text = format!("{}\n", program.len());
    for Insn { code, jt, jf, k } in program {
        let _ = writeln!(text, "{code} {jt} {jf} {k}");
    }
    text
}
