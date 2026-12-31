//! Disassembles 32-bit Arm instructions, A32 and T32, with VFP and Advanced SIMD.
//!
//! The encodings are in three tables, written from the Arm Architecture Reference Manual
//! for Armv8-A and from the machine-readable description that Arm publishes. A line has
//! the bits, with a letter for each bit of a field and `-` for a bit that does not
//! matter, and then the text. The first line that fits an instruction is the one that
//! counts. In the text, `{r:d}` is the register that field `d` names, `{d:i*4}` a number
//! made from field `i`, `{?u:s|u}` a choice by field `u`, where `!` means that the value
//! is not allocated, and the other words in braces are described where they are read.
//! Braces that are printed are written as parentheses, parentheses as angle brackets,
//! and a tab as `~`.
#![forbid(unsafe_code)]
use bu_a64::{Branch, BranchKind, Style, Token};
use std::{borrow::Cow, fmt::Write, sync::OnceLock};

mod operand;
#[cfg(test)]
mod tests;

/// How registers are named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Names {
    /// By the names that have a purpose from r10 on.
    Gcc,
    Raw,
    /// As in the architecture's documents.
    Std,
    Apcs,
    Atpcs,
    SpecialAtpcs,
}

pub struct Inst {
    pub size: usize,
    /// Everything after the encoding column and its tab.
    pub tokens: Vec<Token>,
    pub branch: Option<Branch>,
}

const CONDITIONS: [&str; 16] = [
    "eq", "ne", "cs", "cc", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le", "", "",
];

struct Row {
    mask: u32,
    value: u32,
    /// The runs of bits of each field: its letter, lowest bit, and width.
    runs: Vec<(u8, u8, u8)>,
    text: &'static str,
}

struct Tables {
    /// The rows of A32, of VFP and Advanced SIMD, and of T32's long instructions, by the
    /// first byte of the instruction.
    arm: Vec<Vec<Row>>,
    vector: Vec<Vec<Row>>,
    long: Vec<Vec<Row>>,
    /// The rows of T32's short instructions, by their first byte.
    short: Vec<Vec<Row>>,
}

fn table(text: &'static str, width: usize) -> Vec<Vec<Row>> {
    let mut rows: Vec<Vec<Row>> = (0..256).map(|_| Vec::new()).collect();
    for line in text.lines().filter(|l| !l.starts_with(';')) {
        let Some((bits, text)) = line.split_once(' ').filter(|(b, _)| b.len() == width) else {
            continue;
        };
        let of = |set: &[u8]| {
            bits.bytes()
                .fold(0u32, |sum, b| sum << 1 | u32::from(set.contains(&b)))
        };
        let (mask, value) = (of(b"01"), of(b"1"));
        let mut runs: Vec<(u8, u8, u8)> = Vec::new();
        for (i, b) in bits.bytes().enumerate() {
            let place = (width - 1 - i) as u8;
            match runs.last_mut() {
                Some(run) if run.0 == b && run.1 == place + 1 => {
                    (run.1, run.2) = (place, run.2 + 1)
                }
                _ => runs.push((b, place, 1)),
            }
        }
        runs.retain(|run| run.0.is_ascii_alphabetic());
        let shift = width - 8;
        for (byte, list) in rows.iter_mut().enumerate() {
            let byte = byte as u32;
            let conditional = bits.starts_with("cccc") && byte >> 4 == 15;
            if (byte ^ value >> shift) & mask >> shift & 255 == 0 && !conditional {
                list.push(Row {
                    mask,
                    value,
                    runs: runs.clone(),
                    text,
                })
            }
        }
    }
    rows
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let t32 = include_str!("t32.txt");
        Tables {
            arm: table(include_str!("a32.txt"), 32),
            vector: table(include_str!("vector.txt"), 32),
            long: table(t32, 32),
            short: table(t32, 16),
        }
    })
}

/// An instruction and what its text depends on besides its bits.
struct At<'a> {
    word: u32,
    row: &'a Row,
    pc: u64,
    thumb: bool,
    /// The condition of an instruction in an IT block.
    block: Option<u8>,
    names: Names,
}

impl At<'_> {
    /// The program counter that the instruction sees.
    fn ahead(&self) -> u64 {
        self.pc.wrapping_add(if self.thumb { 4 } else { 8 })
    }
    /// The program counter as the base of an address.
    fn base(&self) -> u64 {
        self.ahead() & !3
    }
    /// The value of the fields that `letters` name, the first one highest.
    fn field(&self, letters: &str) -> u32 {
        let mut value = 0;
        for letter in letters.bytes() {
            for &(_, lo, len) in self.row.runs.iter().filter(|r| r.0 == letter) {
                value = value << len | self.word >> lo & ((1u64 << len) - 1) as u32
            }
        }
        value
    }
    fn is(&self, letter: &str) -> bool {
        self.field(letter) != 0
    }

    /// The value of `i`, `ij`, `i*4`, `i+1`, or `32-i`.
    fn sum(&self, text: &str) -> Option<u32> {
        if let Some((from, letters)) = text.split_once('-') {
            return from.parse::<u32>().ok()?.checked_sub(self.field(letters));
        }
        let end = text.find(['*', '+']).unwrap_or(text.len());
        let (letters, rest) = text.split_at(end);
        let value = self.field(letters);
        Some(match rest.split_at(rest.len().min(1)) {
            ("*", n) => value.wrapping_mul(n.parse().ok()?),
            ("+", n) => value.wrapping_add(n.parse().ok()?),
            _ => value,
        })
    }

    fn register(&self, n: u32) -> &'static str {
        const COMMON: [&str; 13] = [
            "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12",
        ];
        const ARGUMENTS: [&str; 4] = ["a1", "a2", "a3", "a4"];
        let n = (n & 15) as usize;
        match (self.names, n) {
            (Names::Gcc, 0..=9) | (Names::Raw | Names::Std, 0..=12) => COMMON[n],
            (Names::Raw, _) => ["r13", "r14", "r15"][n - 13],
            (Names::Apcs | Names::Atpcs | Names::SpecialAtpcs, 0..=3) => ARGUMENTS[n],
            (Names::Apcs, 4..=9) => ["v1", "v2", "v3", "v4", "v5", "v6"][n - 4],
            (Names::Atpcs, 4..=11) => ["v1", "v2", "v3", "v4", "v5", "v6", "v7", "v8"][n - 4],
            (Names::Atpcs | Names::SpecialAtpcs, 12..) => ["IP", "SP", "LR", "PC"][n - 12],
            (Names::SpecialAtpcs, _) => ["v1", "v2", "v3", "WR", "v5", "SB", "SL", "FP"][n - 4],
            _ => ["sl", "fp", "ip", "sp", "lr", "pc"][n - 10],
        }
    }
}

/// The text of an instruction as it is put together.
struct Out {
    tokens: Vec<Token>,
    text: String,
    /// A number to show once more in hexadecimal.
    comment: Option<u32>,
    /// An address to show in a comment, and other words for one.
    near: Option<u64>,
    last: &'static str,
    branch: Option<Branch>,
    /// What the text so far ends in: the mnemonic, the operands, or a comment.
    place: Place,
}
#[derive(PartialEq)]
enum Place {
    Mnemonic,
    Operands,
    Comment,
}

/// The words of the operands that are written like a part of the mnemonic.
const WORDS: [&str; 41] = [
    "lsl", "lsr", "asr", "ror", "rrx", "sy", "st", "ld", "ish", "ishst", "ishld", "un", "unst",
    "nshld", "osh", "oshst", "oshld", "be", "le", "a", "i", "f", "ai", "af", "if", "aif", "csync",
    "eq", "ne", "cs", "cc", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "al",
];

impl Out {
    fn put(&mut self, text: &str) {
        self.text.push_str(text)
    }

    /// Colors the text put so far.
    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        let mut rest = &*text;
        while let Some(first) = rest.bytes().next() {
            let word = |s: &str| {
                s.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.'))
                    .unwrap_or(s.len())
            };
            let (end, style) = match self.place {
                Place::Comment => (rest.len(), Style::Comment),
                Place::Mnemonic => match rest.find('\t') {
                    Some(0) => {
                        self.place = Place::Operands;
                        (1, Style::Text)
                    }
                    end => (end.unwrap_or(rest.len()), Style::Mnemonic),
                },
                Place::Operands => match first {
                    _ if rest.trim_start_matches('\t').starts_with('@') => {
                        self.place = Place::Comment;
                        continue;
                    }
                    b'#' => (
                        1 + usize::from(rest[1..].starts_with('-'))
                            + word(rest[1..].trim_start_matches('-')),
                        Style::Immediate,
                    ),
                    b'0'..=b'9' => (word(rest), Style::Immediate),
                    b'a'..=b'z' | b'A'..=b'Z' => {
                        let end = word(rest);
                        if WORDS.contains(&&rest[..end]) {
                            (end, Style::SubMnemonic)
                        } else {
                            // The element of a vector goes with it.
                            let element = rest[end..].starts_with('[');
                            let close = rest.find(']').filter(|_| element);
                            (close.map_or(end, |at| at + 1), Style::Register)
                        }
                    }
                    _ => (1, Style::Text),
                },
            };
            let (now, next) = rest.split_at(end);
            let text = Cow::Owned(now.to_string());
            self.tokens.push(Token::Text(style, text));
            rest = next;
        }
    }

    fn address(&mut self, target: u64, kind: BranchKind) {
        self.flush();
        let target = target & 0xffff_ffff;
        self.tokens.push(Token::Target(target));
        self.branch = Some(Branch { target, kind });
    }
    fn note(&mut self, target: u64) {
        self.flush();
        self.tokens.push(Token::Note(target & 0xffff_ffff));
    }

    /// "#5", and how it looks in hexadecimal if it is not small.
    fn number(&mut self, value: i32) {
        self.put("#");
        self.plain(value)
    }
    fn plain(&mut self, value: i32) {
        write!(self.text, "{value}").unwrap_or_default();
        if !(-16..=32).contains(&value) {
            self.comment = Some(value as u32)
        }
    }
}

/// The first row that fits and allows the values of its fields.
fn find(rows: &[Row], word: u32, at: impl Fn(&Row) -> Option<Inst>) -> Option<Inst> {
    rows.iter()
        .filter(|row| word & row.mask == row.value)
        .find_map(at)
}

/// The instruction that a row describes, or none if a field has a value without meaning.
fn write(at: &At, size: usize) -> Option<Inst> {
    let mut out = Out {
        tokens: Vec::with_capacity(8),
        text: String::with_capacity(48),
        comment: None,
        near: None,
        last: "",
        branch: None,
        place: Place::Mnemonic,
    };
    let mut rest = at.row.text;
    let mut tab = false;
    while let Some(first) = rest.chars().next() {
        if first == '{' {
            let end = rest.find('}')?;
            operand::write(at, &rest[1..end], &mut out)?;
            rest = &rest[end + 1..];
            continue;
        }
        out.text.push(match first {
            '(' => '{',
            ')' => '}',
            '<' => '(',
            '>' => ')',
            '~' => '\t',
            ' ' if !tab => '\t',
            other => other,
        });
        tab |= matches!(first, ' ' | '~');
        rest = &rest[1..];
    }
    if let Some(target) = out.near {
        out.put("\t@ ");
        out.note(target)
    }
    if !out.last.is_empty() {
        write!(out.text, "\t@{}", out.last).ok()?;
    }
    if let Some(value) = out.comment {
        write!(out.text, "\t@ {value:#x}").ok()?;
    }
    out.flush();
    Some(Inst {
        size,
        tokens: out.tokens,
        branch: out.branch,
    })
}

/// Reads an A32 instruction. None is one that is not defined.
pub fn arm(word: u32, pc: u64, names: Names) -> Option<Inst> {
    let tables = tables();
    let first = (word >> 24) as usize;
    let at = |row: &Row| {
        let at = At {
            word,
            row,
            pc,
            thumb: false,
            block: None,
            names,
        };
        write(&at, 4)
    };
    find(&tables.vector[first], word, at).or_else(|| find(&tables.arm[first], word, at))
}

/// Whether a T32 instruction that starts with this halfword has a second one.
pub fn is_long(first: u16) -> bool {
    first >= 0xe800
}

/// The condition that an IT block gives to the instruction after `before`, the halfwords
/// just before it, the last one last.
pub fn block(before: &[u16]) -> Option<u8> {
    for (i, &it) in before.iter().enumerate().rev() {
        if it & 0xff00 != 0xbf00 || it & 15 == 0 {
            continue;
        }
        // After a halfword that starts no long instruction, an instruction starts.
        let long = before[..i].iter().rev().take_while(|half| is_long(**half));
        if long.count() % 2 == 1 {
            // This is the second half of an instruction.
            continue;
        }
        let (mut next, mut count) = (i + 1, 0);
        while let Some(&half) = before.get(next) {
            next += 1 + usize::from(is_long(half));
            count += 1;
        }
        if next != before.len() || count >= 4 - (it & 15).trailing_zeros() {
            return None;
        }
        let first = (it >> 4 & 15) as u8;
        return Some(match count {
            0 => first,
            n => first & 14 | (it >> (4 - n) & 1) as u8,
        });
    }
    None
}

/// Reads a T32 instruction. None is one that is not defined.
pub fn thumb(first: u16, second: u16, pc: u64, block: Option<u8>, names: Names) -> Option<Inst> {
    let tables = tables();
    let with = |word: u32, size: usize| {
        move |row: &Row| {
            let at = At {
                word,
                row,
                pc,
                thumb: true,
                block,
                names,
            };
            write(&at, size)
        }
    };
    if !is_long(first) {
        let word = u32::from(first);
        return find(&tables.short[usize::from(first >> 8)], word, with(word, 2));
    }
    let word = u32::from(first) << 16 | u32::from(second);
    let top = (word >> 24) as usize;
    // Advanced SIMD has its own first byte, and the rest is as in A32.
    let vector = match top {
        0xef | 0xff => Some(0xf200_0000 | (word >> 28 & 1) << 24 | word & 0xff_ffff),
        0xf9 if word >> 20 & 1 == 0 => Some(0xf400_0000 | word & 0xff_ffff),
        0xec..=0xee | 0xfc..=0xfe => Some(word),
        _ => None,
    };
    vector
        .and_then(|v| find(&tables.vector[(v >> 24) as usize], v, with(v, 4)))
        .or_else(|| find(&tables.long[top], word, with(word, 4)))
        .or_else(|| {
            // So do the coprocessors.
            let other = matches!(top, 0xec..=0xee | 0xfc..=0xfe).then_some(&tables.arm[top])?;
            find(other, word, with(word, 4))
        })
}
