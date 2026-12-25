//! The filters that can come before LZMA in a chain: Delta (.xz 5.3.3) and
//! the ones for the branches of eight processors (.xz 5.3.2). A branch filter
//! turns the relative address of a call or a jump into the absolute one, so
//! that calls of one function look alike. See README.md for where the
//! conversions come from.
use super::{error, UNSUPPORTED};
use std::io::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    /// The distance, from 1 to 256.
    Delta(usize),
    /// A processor, and the address that the first byte stands for.
    Branch(Branch, u32),
}
/// In the order of the identifiers, which start with 4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Branch {
    X86,
    PowerPc,
    Ia64,
    Arm,
    ArmThumb,
    Sparc,
    Arm64,
    RiscV,
}
use Branch::*;

const FIRST: u8 = 4;
const BRANCHES: [(Branch, &str); 8] = [
    (X86, "x86"),
    (PowerPc, "powerpc"),
    (Ia64, "ia64"),
    (Arm, "arm"),
    (ArmThumb, "armthumb"),
    (Sparc, "sparc"),
    (Arm64, "arm64"),
    (RiscV, "riscv"),
];
impl Branch {
    pub fn new(name: &str) -> Option<Self> {
        BRANCHES.iter().find(|b| b.1 == name).map(|b| b.0)
    }
    pub(crate) fn from_id(id: u64) -> Option<Self> {
        let n = id.checked_sub(u64::from(FIRST))?;
        BRANCHES.get(n as usize).map(|b| b.0)
    }
    pub(crate) fn id(self) -> u8 {
        FIRST + self as u8
    }
    /// What the start address must be a multiple of.
    fn alignment(self) -> u32 {
        match self {
            X86 => 1,
            ArmThumb | RiscV => 2,
            PowerPc | Arm | Sparc | Arm64 => 4,
            Ia64 => 16,
        }
    }
}
impl Filter {
    pub(crate) fn check(self) -> Result<Self> {
        let good = match self {
            Self::Delta(distance) => (1..=256).contains(&distance),
            Self::Branch(branch, start) => start.is_multiple_of(branch.alignment()),
        };
        good.then_some(self).ok_or_else(|| error(UNSUPPORTED))
    }
}
/// As the option that asks for it.
impl std::fmt::Display for Filter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Delta(distance) => write!(f, "--delta=dist={distance}"),
            Self::Branch(branch, start) => {
                write!(f, "--{}", BRANCHES[branch as usize].1)?;
                match start {
                    0 => Ok(()),
                    n if n % (1 << 20) == 0 => write!(f, "=start={}MiB", n >> 20),
                    n if n % (1 << 10) == 0 => write!(f, "=start={}KiB", n >> 10),
                    n => write!(f, "=start={n}"),
                }
            }
        }
    }
}

/// One filter at work, in one direction.
pub(crate) enum Stage {
    Delta {
        distance: usize,
        at: usize,
        ring: Box<[u8; 256]>,
        encode: bool,
    },
    Branch {
        branch: Branch,
        /// The address of the next byte.
        address: u32,
        /// Bytes that wait for the rest of an instruction.
        tail: Vec<u8>,
        /// For x86, which of the last three bytes could have begun a call but
        /// were left alone. The lowest bit is the last byte.
        near: u8,
        encode: bool,
    },
}
impl Stage {
    pub(crate) fn new(filter: Filter, encode: bool) -> Self {
        match filter {
            Filter::Delta(distance) => Self::Delta {
                distance,
                at: 0,
                ring: Box::new([0; 256]),
                encode,
            },
            Filter::Branch(branch, address) => Self::Branch {
                branch,
                address,
                tail: vec![],
                near: 0,
                encode,
            },
        }
    }
    /// How many bytes wait for the next ones.
    pub(crate) fn held(&self) -> usize {
        match self {
            Self::Delta { .. } => 0,
            Self::Branch { tail, .. } => tail.len(),
        }
    }
    /// Convert what follows `from`. Bytes that cannot be decided yet are taken
    /// away and come back with the next ones. At the end they stay as they are.
    pub(crate) fn run(&mut self, data: &mut Vec<u8>, from: usize, end: bool) {
        match self {
            Self::Delta {
                distance,
                at,
                ring,
                encode,
            } => {
                for b in &mut data[from..] {
                    let before = ring[at.wrapping_sub(*distance) & 255];
                    let original = if *encode {
                        std::mem::replace(b, b.wrapping_sub(before))
                    } else {
                        *b = b.wrapping_add(before);
                        *b
                    };
                    ring[*at & 255] = original;
                    *at = at.wrapping_add(1);
                }
            }
            Self::Branch {
                branch,
                address,
                tail,
                near,
                encode,
            } => {
                if !tail.is_empty() {
                    data.splice(from..from, tail.drain(..));
                }
                let bytes = &mut data[from..];
                let pc = *address;
                let done = match *branch {
                    X86 => x86(bytes, pc, *encode, near),
                    RiscV => riscv(bytes, pc, *encode),
                    ArmThumb => thumb(bytes, pc, *encode),
                    Ia64 => ia64(bytes, pc, *encode),
                    Arm => words(bytes, pc, *encode, arm),
                    Arm64 => words(bytes, pc, *encode, arm64),
                    PowerPc => words(bytes, pc, *encode, |w, pc, sign| {
                        powerpc(w.swap_bytes(), pc, sign).swap_bytes()
                    }),
                    Sparc => words(bytes, pc, *encode, |w, pc, sign| {
                        sparc(w.swap_bytes(), pc, sign).swap_bytes()
                    }),
                };
                *address = pc.wrapping_add(done as u32);
                if !end {
                    tail.extend_from_slice(&data[from + done..]);
                    data.truncate(from + done);
                }
            }
        }
    }
}

fn get(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}
fn set(data: &mut [u8], at: usize, word: u32) {
    data[at..at + 4].copy_from_slice(&word.to_le_bytes())
}
/// Relative to absolute adds the address, and back takes it away.
fn moved(value: u32, by: u32, encode: bool) -> u32 {
    if encode {
        value.wrapping_add(by)
    } else {
        value.wrapping_sub(by)
    }
}

/// The processors whose instructions are aligned words.
#[inline(always)]
fn words(data: &mut [u8], pc: u32, encode: bool, f: impl Fn(u32, u32, bool) -> u32) -> usize {
    let mut pc = pc;
    for bytes in data.chunks_exact_mut(4) {
        let word = u32::from_le_bytes((&*bytes).try_into().unwrap());
        bytes.copy_from_slice(&f(word, pc, encode).to_le_bytes());
        pc = pc.wrapping_add(4);
    }
    data.len() & !3
}
/// BL that is always taken. Its 24 bits count words from two words ahead.
#[inline(always)]
fn arm(w: u32, pc: u32, encode: bool) -> u32 {
    if w >> 24 != 0xeb {
        return w;
    }
    0xeb00_0000 | moved(w, pc.wrapping_add(8) >> 2, encode) & 0xff_ffff
}
/// BL, whose 26 bits count words, and ADRP, whose 21 bits count pages of
/// 4 KiB. Of ADRP only distances under 512 MiB are converted.
#[inline(always)]
fn arm64(w: u32, pc: u32, encode: bool) -> u32 {
    if w >> 26 == 0x25 {
        return 0x9400_0000 | moved(w, pc >> 2, encode) & 0x3ff_ffff;
    }
    if w & 0x9f00_0000 != 0x9000_0000 {
        return w;
    }
    let pages = (w >> 5 & 0x7_ffff) << 2 | w >> 29 & 3;
    if (0x2_0000..0x1e_0000).contains(&pages) {
        return w;
    }
    let to = moved(pages, pc >> 12, encode) & 0x3_ffff;
    let to = to | ((to >> 17) * 0x1c_0000);
    0x9000_0000 | w & 31 | (to & 3) << 29 | (to >> 2) << 5
}
/// BL with a relative address, in a big-endian word.
#[inline(always)]
fn powerpc(w: u32, pc: u32, encode: bool) -> u32 {
    if w & 0xfc00_0003 != 0x4800_0001 {
        return w;
    }
    w & 0xfc00_0003 | moved(w, pc, encode) & 0x3ff_fffc
}
/// CALL within 16 MiB, in a big-endian word.
#[inline(always)]
fn sparc(w: u32, pc: u32, encode: bool) -> u32 {
    if !matches!(w >> 22, 0x100 | 0x1ff) {
        return w;
    }
    let to = moved(w, pc >> 2, encode) & 0x7f_ffff;
    0x4000_0000 | to | ((to >> 22) * 0x3fc0_0000)
}
/// The pair of halves that makes a BL.
fn thumb(data: &mut [u8], pc: u32, encode: bool) -> usize {
    let mut at = 0;
    while at + 4 <= data.len() {
        let w = get(data, at);
        if w & 0xf800_f800 != 0xf800_f000 {
            at += 2;
            continue;
        }
        let to = (w & 0x7ff) << 11 | w >> 16 & 0x7ff;
        let to = moved(to, pc.wrapping_add(at as u32 + 4) >> 1, encode);
        set(
            data,
            at,
            0xf800_f000 | to >> 11 & 0x7ff | (to & 0x7ff) << 16,
        );
        at += 4;
    }
    at
}
/// Bundles of 16 bytes: 5 bits that say what the three slots of 41 bits are,
/// and the slots. A relative call has the major opcode 5.
fn ia64(data: &mut [u8], pc: u32, encode: bool) -> usize {
    let mut pc = pc;
    for bytes in data.chunks_exact_mut(16) {
        let mut bundle = u128::from_le_bytes((&*bytes).try_into().unwrap());
        // Which slots hold branches, for each template.
        let slots: u8 = match bundle as u8 & 31 {
            0x10 | 0x11 | 0x18 | 0x19 | 0x1c | 0x1d => 0b100,
            0x12 | 0x13 => 0b110,
            0x16 | 0x17 => 0b111,
            _ => 0,
        };
        for slot in (0..3).filter(|slot| slots >> slot & 1 != 0) {
            let shift = 5 + 41 * slot;
            let code = (bundle >> shift) as u64 & ((1 << 41) - 1);
            if code >> 37 != 5 || code >> 9 & 7 != 0 {
                continue;
            }
            let to = (code >> 13) as u32 & 0xf_ffff | ((code >> 36) as u32 & 1) << 20;
            let to = u64::from(moved(to, pc >> 4, encode));
            const FIELD: u64 = (0xf_ffff << 13) | (1 << 36);
            let field = (to & 0xf_ffff) << 13 | (to >> 20 & 1) << 36;
            bundle ^= u128::from(code & FIELD ^ field) << shift;
        }
        bytes.copy_from_slice(&bundle.to_le_bytes());
        pc = pc.wrapping_add(16);
    }
    data.len() & !15
}

/// CALL and JMP, a byte and four of a distance. Code has no fixed places for
/// instructions here, so that a byte that looks like one can be anything. Only
/// a distance under 16 MiB counts, whose top byte is 00 or FF. One that has an
/// earlier candidate right before it counts only if the byte that would be the
/// top one of that candidate is another.
fn x86(data: &mut [u8], pc: u32, encode: bool, near: &mut u8) -> usize {
    let edge = |b: u8| b == 0 || b == 255;
    let mut at = 0;
    while at + 5 <= data.len() {
        if data[at] & 0xfe != 0xe8 {
            if *near == 0 {
                // Go to the next candidate at once.
                let rest = &data[at..data.len() - 4];
                at += rest
                    .iter()
                    .position(|b| b & 0xfe == 0xe8)
                    .unwrap_or(rest.len());
            } else {
                *near = *near << 1 & 7;
                at += 1;
            }
            continue;
        }
        // How far back the only candidate before this one is, if there is one.
        let back = near.trailing_zeros() as usize + 1;
        let alone = *near == 0;
        let good =
            edge(data[at + 4]) && (alone || near.is_power_of_two() && !edge(data[at + 4 - back]));
        if !good {
            *near = (*near << 1 | 1) & 7;
            at += 1;
            continue;
        }
        let next = pc.wrapping_add(at as u32 + 5);
        let mut to = moved(get(data, at + 1), next, encode);
        // The result must not look like one that the check above refuses. A
        // second round leaves the complement of the byte that was there, which
        // is neither 00 nor FF.
        if !alone && edge((to >> (8 * (3 - back))) as u8) {
            to ^= ((1u64 << (8 * (4 - back))) - 1) as u32;
            to = moved(to, next, encode);
        }
        let to = to & 0x1ff_ffff;
        set(data, at + 1, to | ((to >> 24) * 0xff00_0000));
        *near = 0;
        at += 5;
    }
    at
}

/// JAL that links, and AUIPC with the instruction that takes its register. The
/// pair becomes one that keeps the absolute address in one big-endian word, and
/// its AUIPC names register 2, which marks it. A pair that has the mark already
/// is changed to another form, to be told from ours.
fn riscv(data: &mut [u8], pc: u32, encode: bool) -> usize {
    let mut at = 0;
    while at + 8 <= data.len() {
        let w = get(data, at);
        let here = pc.wrapping_add(at as u32);
        let register = w >> 7 & 31;
        if w & 0x7f == 0x6f {
            if !matches!(register, 1 | 5) {
                at += 2;
                continue;
            }
            let to = if encode {
                let distance = (w >> 31) << 20
                    | (w >> 12 & 0xff) << 12
                    | (w >> 20 & 1) << 11
                    | (w >> 21 & 0x3ff) << 1;
                let to = distance.wrapping_add(here) >> 1;
                (to >> 16 & 15) << 12 | (to >> 8 & 0xff) << 16 | (to & 0xff) << 24
            } else {
                let to = (w >> 12 & 15) << 16 | (w >> 16 & 0xff) << 8 | w >> 24;
                let distance = (to << 1).wrapping_sub(here);
                (distance >> 20 & 1) << 31
                    | (distance >> 1 & 0x3ff) << 21
                    | (distance >> 11 & 1) << 20
                    | (distance >> 12 & 0xff) << 12
            };
            set(data, at, w & 0xfff | to);
            at += 4;
            continue;
        }
        if w & 0x7f != 0x17 {
            at += 2;
            continue;
        }
        let second = get(data, at + 4);
        let from = w >> 27;
        if !matches!(register, 0 | 2) {
            if second & 3 != 3 || second >> 15 & 31 != register {
                at += 6;
                continue;
            }
            set(data, at, 0x117 | second << 12);
            if encode {
                // The low part is signed.
                let low = (second as i32 >> 20) as u32;
                let to = (w & 0xffff_f000).wrapping_add(low).wrapping_add(here);
                set(data, at + 4, to.swap_bytes());
            } else {
                set(data, at + 4, w & 0xffff_f000 | second >> 20);
            }
        } else if register == 0 || w >> 12 & 3 != 3 || matches!(from, 0 | 2) {
            at += 4;
            continue;
        } else if encode {
            set(data, at, 0x17 | from << 7 | second & 0xffff_f000);
            set(data, at + 4, second << 20 | w >> 12);
        } else {
            let to = second.swap_bytes().wrapping_sub(here);
            let high = to.wrapping_add(0x800) & 0xffff_f000;
            set(data, at, 0x17 | from << 7 | high);
            set(data, at + 4, w >> 12 | to << 20);
        }
        at += 8;
    }
    at
}

#[test]
fn instructions_can_lie_across_pieces() {
    // The suite compares the conversions with the reference's.
    macro_rules! code {
        ($($name:literal)*) => {
            [$(($name, &include_bytes!(concat!("../../../xz/suite/inputs/", $name, ".in"))[..])),*]
        };
    }
    for (name, code) in code!("x86" "powerpc" "ia64" "arm" "armthumb" "sparc" "arm64" "riscv") {
        let filter = Filter::Branch(Branch::new(name).unwrap(), 0xffff_ff00);
        let convert = |data: &[u8], encode, piece| {
            let mut stage = Stage::new(filter, encode);
            // What is there already is not touched.
            let mut out = b"before".to_vec();
            for bytes in data.chunks(piece) {
                let from = out.len();
                out.extend_from_slice(bytes);
                stage.run(&mut out, from, false);
            }
            let from = out.len();
            stage.run(&mut out, from, true);
            out.split_off(6)
        };
        let whole = convert(code, true, code.len());
        assert_ne!(whole, code, "{name}");
        for piece in [1, 3, 7, 64, 1000] {
            assert_eq!(convert(code, true, piece), whole, "{name}, {piece}");
            assert_eq!(convert(&whole, false, piece), code, "{name}, {piece}");
        }
    }
}
