//! Instruction decoding of 16-bit, 32-bit, and 64-bit x86 for objdump's disassembly.
//!
//! Encodings follow the Intel 64 and IA-32 Architectures Software Developer's Manual,
//! volume 2, chapters 2 to 6. Spellings and color boundaries follow observations of
//! objdump 2.44. [`table`] holds the instructions, and [`operand`] writes what they take.
#![forbid(unsafe_code)]

mod operand;
mod table;
#[cfg(test)]
mod tests;

use bu_a64::{Branch, BranchKind, Style, Token};
use table::{table, Kind, Need, Row};

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// 16, 32, or 64.
    pub bits: u8,
    pub intel: bool,
    /// Write the names of the x87 subtractions and divisions of `%st(i)` as AT&T's assembler
    /// did, which has each one and its reverse the other way around.
    pub swapped: bool,
    /// Give each name its size in AT&T syntax.
    pub suffix: bool,
    /// Give 16-bit and 32-bit operands and addresses another size than `bits` does.
    pub data: Option<u8>,
    pub address: Option<u8>,
}

/// The longest instruction (volume 2, section 2.3.11).
pub const LONGEST: usize = 15;

pub struct Inst {
    pub size: usize,
    pub tokens: Vec<Token>,
    pub branch: Option<Branch>,
}

struct Prefix {
    byte: u8,
    used: bool,
    /// What it means to this instruction.
    word: Option<&'static str>,
}

/// The bytes ended within the instruction.
struct Short;
type Result<T> = std::result::Result<T, Short>;

/// What REX, REX2, VEX, and EVEX say, with each register bit in its place.
#[derive(Clone, Copy, Default)]
struct Extra {
    w: bool,
    r: u8,
    x: u8,
    b: u8,
    vector: u8,
    length: u8,
    broadcast: bool,
    zero: bool,
    mask: u8,
}

struct Decoder<'b> {
    code: &'b [u8],
    at: usize,
    pc: u64,
    o: Options,
    prefixes: Vec<Prefix>,
    /// A REX prefix just before the opcode, and the bits of it that something used.
    rex: u8,
    rex_used: u8,
    kind: Kind,
    e: Extra,
    map: u8,
    opcode: u8,
    modrm: Option<u8>,
    /// Where the bytes after ModRM, SIB, and the displacement start.
    comment: Option<u64>,
    branch: Option<u64>,
    /// A register is one of those that EVEX alone reaches.
    high: bool,
    /// What was read is no instruction.
    bad: bool,
    /// An operand that has to be in memory is a register: one byte only counts.
    back: bool,
    /// Bytes before the opcode, and bytes of the opcode.
    before: usize,
    width: usize,
}

/// A way to round that an instruction does not have.
const ROUND_BAD: [&str; 4] = ["{rn-bad}", "{rd-bad}", "{ru-bad}", "{rz-bad}"];

fn width(t: &Token) -> usize {
    match t {
        Token::Text(_, s) => s.len(),
        _ => 0,
    }
}

/// Decode the instruction at the start of `code`. What is no instruction is one byte
/// long and says so. None means that the bytes end within one.
pub fn decode(code: &[u8], pc: u64, o: Options) -> Option<Inst> {
    let mut d = Decoder {
        code: &code[..code.len().min(LONGEST)],
        at: 0,
        pc,
        o,
        prefixes: Vec::new(),
        rex: 0,
        rex_used: 0,
        kind: Kind::Legacy,
        e: Extra::default(),
        map: 0,
        opcode: 0,
        modrm: None,
        comment: None,
        branch: None,
        high: false,
        bad: false,
        back: false,
        before: 0,
        width: 1,
    };
    match d.run() {
        Ok(inst) => Some(inst),
        Err(Short) if code.len() >= LONGEST => Some(d.nothing()),
        Err(Short) => d.lone(),
    }
}

impl Decoder<'_> {
    fn long(&self) -> bool {
        self.o.bits == 64
    }
    fn byte(&mut self) -> Result<u8> {
        let b = *self.code.get(self.at).ok_or(Short)?;
        self.at += 1;
        Ok(b)
    }
    fn peek(&self) -> Result<u8> {
        self.code.get(self.at).copied().ok_or(Short)
    }
    fn number(&mut self, size: usize) -> Result<u64> {
        let bytes = self.code.get(self.at..self.at + size).ok_or(Short)?;
        self.at += size;
        Ok(bytes.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b)))
    }
    fn signed(&mut self, size: usize) -> Result<u64> {
        let shift = 64 - 8 * size as u32;
        Ok(((self.number(size)? << shift) as i64 >> shift) as u64)
    }

    /// Whether a prefix stands before the opcode. Asking uses it.
    fn takes(&mut self, byte: u8) -> bool {
        let found = self.prefixes.iter_mut().rfind(|p| p.byte == byte);
        found.map(|p| p.used = true).is_some()
    }
    /// Whichever segment an instruction uses, it is the last segment prefix that counts.
    fn use_segment(&mut self) {
        let segment = |p: &&mut Prefix| matches!(p.byte, 0x26 | 0x2e | 0x36 | 0x3e | 0x64 | 0x65);
        if let Some(last) = self.prefixes.iter_mut().rfind(segment) {
            last.used = true
        }
    }
    fn given(&self, byte: u8) -> bool {
        self.prefixes.iter().any(|p| p.byte == byte)
    }
    fn wide(&mut self) -> bool {
        self.rex_used |= 8;
        self.e.w
    }
    /// The size of an operand in bytes: 2, 4, or 8.
    fn operand_size(&mut self) -> usize {
        if self.wide() && self.long() {
            return 8;
        }
        self.narrow()
    }
    /// The same without REX.W.
    fn narrow(&mut self) -> usize {
        if self.long() && self.e.w {
            return 4;
        }
        self.short()
    }
    /// The same when even REX.W does not hide the prefix.
    fn short(&mut self) -> usize {
        let short = self.o.data.unwrap_or(self.o.bits) == 16;
        if self.takes(0x66) != short {
            2
        } else {
            4
        }
    }
    /// The size of what the stack takes, which is 8 or 2 in 64-bit code.
    fn stack_size(&mut self) -> usize {
        if self.long() && self.e.w {
            return 8;
        }
        match self.narrow() {
            4 if self.long() => 8,
            size => size,
        }
    }
    /// The bits of an address without a prefix. A mode ignores what it does not have.
    fn address_bits(&self) -> u8 {
        match (self.o.bits, self.o.address) {
            (64, Some(n @ 32)) | (16 | 32, Some(n @ (16 | 32))) => n,
            (bits, _) => bits,
        }
    }
    fn address_size(&mut self) -> usize {
        let own = self.address_bits();
        match (own, self.takes(0x67)) {
            (64, false) => 8,
            (32, true) if self.long() => 8,
            (32, true) | (16, false) => 2,
            _ => 4,
        }
    }

    fn modrm(&mut self) -> Result<u8> {
        if let Some(m) = self.modrm {
            return Ok(m);
        }
        let m = self.byte()?;
        self.modrm = Some(m);
        Ok(m)
    }

    /// The first prefix by itself, before an instruction that has not ended.
    fn lone(&mut self) -> Option<Inst> {
        let first = self.code.first().copied()?;
        let name = match first {
            0x40..=0x4f if self.long() => operand::rex(first),
            0x26 | 0x2e | 0x36 | 0x3e | 0x64..=0x67 | 0xf0 | 0xf2 | 0xf3 => {
                self.prefix(first).into()
            }
            _ => return None,
        };
        Some(Inst {
            size: 1,
            tokens: vec![Token::Text(Style::Mnemonic, name.into())],
            branch: None,
        })
    }

    /// One byte that starts nothing.
    fn nothing(&mut self) -> Inst {
        Inst {
            size: 1,
            tokens: vec![Token::Text(Style::Text, "(bad)".into())],
            branch: None,
        }
    }

    fn run(&mut self) -> Result<Inst> {
        loop {
            let b = self.peek()?;
            let rex = self.long() && b & 0xf0 == 0x40;
            let wait = b == 0x9b && self.waits();
            if !rex
                && !wait
                && !matches!(
                    b,
                    0x26 | 0x2e | 0x36 | 0x3e | 0x64..=0x67 | 0xf0 | 0xf2 | 0xf3
                )
            {
                if b == 0x9b && self.rex != 0 {
                    let name = operand::rex(self.rex);
                    return Ok(self.alone(name));
                }
                break;
            }
            if self.rex != 0 {
                // A REX prefix that is not the last says nothing, and stands alone.
                let name = operand::rex(self.rex);
                return Ok(self.alone(name));
            }
            self.at += 1;
            if rex {
                self.rex = b;
            } else {
                self.prefixes.push(Prefix {
                    byte: b,
                    used: false,
                    word: None,
                })
            }
        }
        let (r, x, b) = (self.rex >> 2 & 1, self.rex >> 1 & 1, self.rex & 1);
        self.e = Extra {
            w: self.rex & 8 != 0,
            r: r << 3,
            x: x << 3,
            b: b << 3,
            ..Extra::default()
        };
        self.before = self.at;
        let first = self.byte()?;
        let map = self.escape(first)?;
        self.width = self.at - self.before;
        let known = match self.kind {
            Kind::Legacy => true,
            Kind::Vex => matches!(map, Some(1..=3 | 5 | 7)),
            Kind::Evex => map != Some(0) && (map != Some(4) || self.long()),
            Kind::Xop => matches!(map, Some(8..=10)),
        };
        if !known {
            self.kind = Kind::Legacy;
            self.width = 1;
            return Ok(self.failed());
        }
        if (self.kind, map) == (Kind::Legacy, Some(0)) && matches!(first, 0xd8..=0xdf) {
            self.width = 2
        }
        let Some(map) = map else {
            return Ok(self.failed());
        };
        self.map = map;
        if (self.kind, map, self.opcode) == (Kind::Legacy, 1, 0x0f) {
            return self.amd();
        }
        let Some(row) = self.find(map)? else {
            return Ok(self.failed());
        };
        self.write(row)
    }
    /// Whether FWAIT stands before an instruction of the x87 unit, as a prefix of it.
    fn waits(&self) -> bool {
        let prefix = |b: &&u8| {
            matches!(
                **b,
                0x26 | 0x2e | 0x36 | 0x3e | 0x64..=0x67 | 0x9b | 0xf0 | 0xf2 | 0xf3
            ) || self.long() && **b & 0xf0 == 0x40
        };
        let next = self.code[self.at..].iter().find(|b| !prefix(b));
        matches!(next, Some(0xd8..=0xdf))
    }

    /// Read what comes before the opcode, and the opcode. None means that it cannot be.
    fn escape(&mut self, first: u8) -> Result<Option<u8>> {
        let second = self.code.get(self.at).copied().unwrap_or(0);
        // LDS, LES, and BOUND take memory only, so ModRM tells them in 32-bit code.
        let vector = self.long() || second >= 0xc0;
        match first {
            0x0f => {
                self.opcode = self.byte()?;
                let map = match self.opcode {
                    0x38 => 2,
                    0x3a => 3,
                    _ => return Ok(Some(1)),
                };
                self.opcode = self.byte()?;
                Ok(Some(map))
            }
            0xc5 if vector => {
                let p = self.byte()?;
                self.kind = Kind::Vex;
                self.e = Extra {
                    r: (!p >> 7) << 3,
                    vector: !p >> 3 & 15,
                    length: p >> 2 & 1,
                    ..Extra::default()
                };
                self.finish(p, 1)
            }
            0xc4 if vector => {
                let (p, q) = (self.byte()?, self.byte()?);
                self.kind = Kind::Vex;
                self.triple(p, q);
                self.finish(q, p & 31)
            }
            0x8f if second & 31 >= 8 => {
                let (p, q) = (self.byte()?, self.byte()?);
                self.kind = Kind::Xop;
                self.triple(p, q);
                self.finish(q, p & 31)
            }
            0x62 if vector => {
                let (p, q, s) = (self.byte()?, self.byte()?, self.byte()?);
                self.kind = Kind::Evex;
                if !self.long() && p & 8 != 0 && !matches!(p & 7, 0 | 4) {
                    self.at = self.before + 3;
                    return Ok(None);
                }
                let bit = |byte: u8, from: u8, to: u8| (byte >> from & 1) << to;
                self.e = Extra {
                    w: q & 128 != 0,
                    r: bit(!p, 7, 3) | bit(!p, 4, 4),
                    x: bit(!p, 6, 3) | bit(!q, 2, 4),
                    b: bit(!p, 5, 3) | bit(p, 3, 4),
                    vector: !q >> 3 & 15 | bit(!s, 3, 4),
                    length: s >> 5 & 3,
                    broadcast: s & 16 != 0,
                    zero: s & 128 != 0,
                    mask: s & 7,
                };
                self.finish(q, p & 7)
            }
            _ => {
                self.opcode = first;
                Ok(Some(0))
            }
        }
    }
    fn triple(&mut self, p: u8, q: u8) {
        self.e = Extra {
            w: q & 128 != 0,
            r: (!p >> 7) << 3,
            x: (!p >> 6 & 1) << 3,
            b: (!p >> 5 & 1) << 3,
            vector: !q >> 3 & 15,
            length: q >> 2 & 1,
            ..Extra::default()
        };
    }
    /// The prefix that a compact form holds counts as one of its own, already used.
    fn finish(&mut self, last: u8, map: u8) -> Result<Option<u8>> {
        self.rex_used = 0;
        if !self.long() {
            // There are eight registers only.
            self.e.r = 0;
            self.e.x = 0;
            self.e.b = 0;
            self.e.vector &= 7;
        }
        self.opcode = self.byte()?;
        self.need(last & 3);
        Ok(Some(map))
    }
    fn need(&mut self, pp: u8) {
        self.e.length |= pp << 6;
    }

    /// The prefix that selects among instructions: for the compact forms, their own.
    fn selector(&self) -> u8 {
        if self.kind != Kind::Legacy {
            return [0, 0x66, 0xf3, 0xf2][usize::from(self.e.length >> 6)];
        }
        let last = self
            .prefixes
            .iter()
            .rfind(|p| matches!(p.byte, 0xf2 | 0xf3));
        match last {
            Some(p) => p.byte,
            None if self.given(0x66) => 0x66,
            None => 0,
        }
    }

    fn find(&mut self, map: u8) -> Result<Option<&'static Row>> {
        let selector = self.selector();
        let m = self.code.get(self.at).copied();
        if self.kind == Kind::Legacy {
            let register = m.is_some_and(|m| m >= 0xc0);
            if map == 1 && matches!(self.opcode, 0x1a..=0x1c | 0x1e) {
                self.takes(0x66);
            }
            let only = table().rows(self.kind, map, self.opcode).iter().any(|r| {
                r.need != Need::Any
                    && r.reg.is_none_or(|n| m.is_some_and(|m| m >> 3 & 7 == n))
                    && r.rm.is_none_or(|n| m.is_some_and(|m| m & 7 == n))
                    && r.memory.is_none_or(|n| {
                        n != register
                            || !matches!(
                                (map, self.opcode),
                                (1, 1 | 0x1a..=0x1c | 0x1e | 0xae | 0xc7)
                            )
                    })
            });
            if only && selector != 0 && !matches!((map, self.opcode), (0, 0x63 | 0x90)) {
                self.takes(selector);
            }
        }
        let mut length = self.e.length & 3;
        let register = m.is_some_and(|m| m >= 0xc0);
        if self.kind == Kind::Evex && self.e.broadcast && register {
            // The length is the way to round.
            length = 2
        }
        let need = |r: &Row| match r.need {
            Need::Any => true,
            Need::Plain => selector == 0 || selector == 0x66,
            Need::Only(b) => b == selector,
        };
        if self.kind != Kind::Legacy && !self.long() {
            // The bit that makes a general register wide says nothing in 32-bit code.
            let wide = |r: &Row| r.w == Some(true) && r.long == Some(true) && need(r);
            if table().rows(self.kind, map, self.opcode).iter().any(wide) {
                self.e.w = false
            }
        }
        for row in table().rows(self.kind, map, self.opcode) {
            let fits = need(row);
            let plain = row.names[0] != "nop" || self.opcode != 0x90;
            if !(fits && plain || !plain && self.e.b == 0 && !self.given(0x66))
                || row.w.is_some_and(|w| w != self.e.w)
                || row.lengths >> length & 1 == 0
                || row.long.is_some_and(|l| l != self.long())
            {
                continue;
            }
            if row.reg.is_some() || row.rm.is_some() || row.memory.is_some() {
                let m = m.ok_or(Short)?;
                if row.reg.is_some_and(|n| n != m >> 3 & 7)
                    || row.rm.is_some_and(|n| n != m & 7)
                    || row.memory.is_some_and(|n| n == register)
                    || row.relative && m & 0xc7 != 5
                {
                    continue;
                }
                self.modrm()?;
            }
            if self.kind == Kind::Legacy {
                match row.need {
                    Need::Only(b @ 1..) => {
                        self.takes(b);
                    }
                    Need::Plain => {
                        self.takes(0x66);
                    }
                    _ => {}
                }
            }
            // VEX.vvvv has to be 1111 when it names nothing.
            let gather = row.operands.iter().any(|o| o.starts_with('U'));
            let mask = if gather { 15 } else { 31 };
            let named = row.operands.iter().any(|o| o.starts_with(['H', 'B', 'h']));
            if !named && self.e.vector & mask != 0 {
                return Ok(None);
            }
            if self.kind == Kind::Legacy && (map, self.opcode) == (0, 0x90) {
                self.takes(0x66);
            }
            if row.w.is_some() {
                self.rex_used |= 8
            }
            return Ok(Some(row));
        }
        // An instruction that takes memory alone says so when it gets a register.
        let reg = |r: &&Row| r.reg.is_none_or(|n| m.is_some_and(|m| m >> 3 & 7 == n));
        let mut rows = table().rows(self.kind, map, self.opcode).iter().filter(reg);
        let unit = (self.kind, map, self.opcode & 0xf8) == (Kind::Legacy, 0, 0xd8);
        let need = |r: &Row| {
            r.need == Need::Any
                || r.need == Need::Plain && matches!(selector, 0 | 0x66)
                || r.need == Need::Only(selector)
        };
        if register && !unit && !rows.clone().any(|r| r.memory == Some(false) && need(r)) {
            let row = rows.find(|r| {
                need(r)
                    && r.w.is_none_or(|w| w == self.e.w)
                    && r.lengths >> length & 1 != 0
                    && r.long.is_none_or(|l| l == self.long())
                    && r.operands.iter().any(|o| o.starts_with('M'))
            });
            if row.is_some_and(|r| r.w.is_some()) {
                self.rex_used |= 8
            }
            return Ok(row);
        }
        Ok(None)
    }

    /// A prefix as an instruction of its own.
    fn alone(&mut self, name: String) -> Inst {
        self.rex = 0;
        let mut tokens = self.unused();
        tokens.push(Token::Text(Style::Mnemonic, name.into()));
        Inst {
            size: self.at,
            tokens,
            branch: None,
        }
    }

    fn failed(&mut self) -> Inst {
        let size = self.before + self.width;
        // A prefix that no instruction with this opcode has, or a register that none
        // names, is nothing at all.
        let rows = table().rows(self.kind, self.map, self.opcode);
        let selector = self.selector();
        let fits = |r: &Row| match r.need {
            Need::Any => true,
            Need::Plain => matches!(selector, 0 | 0x66),
            Need::Only(b) => b == selector,
        };
        let named = |r: &Row| {
            r.operands
                .iter()
                .any(|o| o.starts_with(['H', 'B', 'h', 'U']))
        };
        let quiet = (self.kind, self.map, selector) == (Kind::Legacy, 1, 0)
            && !matches!(self.opcode, 0x6c | 0x6d);
        let other = !quiet && !rows.is_empty() && !rows.iter().any(fits);
        let extra = self.kind != Kind::Legacy
            && self.e.vector != 0
            && !rows
                .iter()
                .any(|r| fits(r) && named(r) && r.w.is_none_or(|w| w == self.e.w));
        if other || extra {
            return Inst {
                size,
                tokens: vec![Token::Text(Style::Text, "(bad)".into())],
                branch: None,
            };
        }
        let mut tokens = self.unused();
        // The reference ends a name here, which shows when it writes colors.
        tokens.push(Token::Text(Style::Mnemonic, "".into()));
        let mut text = |s: &'static str| tokens.push(Token::Text(Style::Text, s.into()));
        text("(bad)");
        if self.kind == Kind::Evex {
            let round = self.e.broadcast && self.peek().is_ok_and(|m| m >= 0xc0);
            if self.e.mask != 0 || self.e.zero || round {
                text(" ")
            }
            if self.e.mask != 0 {
                text("{");
                let sign = if self.o.intel { "" } else { "%" };
                let name = format!("{sign}k{}", self.e.mask);
                tokens.push(Token::Text(Style::Register, name.into()));
                tokens.push(Token::Text(Style::Text, "}".into()));
            }
            let mut text = |s: &'static str| tokens.push(Token::Text(Style::Text, s.into()));
            if self.e.zero {
                text("{z}")
            }
            if round {
                text(ROUND_BAD[usize::from(self.e.length & 3)])
            }
        }
        Inst {
            size,
            tokens,
            branch: None,
        }
    }

    fn name_prefix(&mut self, byte: u8, word: &'static str) {
        if let Some(p) = self.prefixes.iter_mut().rfind(|p| p.byte == byte) {
            p.word = Some(word)
        }
    }

    /// The names of the prefixes that did nothing.
    fn unused(&mut self) -> Vec<Token> {
        let mut out = Vec::new();
        for i in 0..self.prefixes.len() {
            let word = self.prefixes[i].word;
            if !self.prefixes[i].used || word.is_some() {
                let name = word.unwrap_or(self.prefix(self.prefixes[i].byte));
                out.push(Token::Text(Style::Mnemonic, format!("{name} ").into()))
            }
        }
        let used = if self.kind == Kind::Legacy {
            self.rex_used
        } else {
            0
        };
        let plain = self.rex == 0x40 && used & 0x40 == 0;
        if self.rex & 15 & !used != 0 || plain {
            let name = operand::rex(self.rex);
            out.push(Token::Text(Style::Mnemonic, format!("{name} ").into()))
        }
        out
    }
    fn prefix(&self, byte: u8) -> &'static str {
        match byte {
            0x26 => "es",
            0x2e => "cs",
            0x36 => "ss",
            0x3e => "ds",
            0x64 => "fs",
            0x65 => "gs",
            0x66 if self.o.data.unwrap_or(self.o.bits) == 16 => "data32",
            0x66 => "data16",
            0x67 if self.long() && self.address_bits() == 32 => "addr64",
            0x67 if self.address_bits() == 32 => "addr16",
            0x67 => "addr32",
            0x9b => "fwait",
            0xf0 => "lock",
            0xf2 => "repnz",
            _ => "repz",
        }
    }

    fn write(&mut self, row: &'static Row) -> Result<Inst> {
        let mut parts: Vec<Vec<Token>> = Vec::new();
        // The register in the last byte is read after the bytes of an address.
        let late = |o: &str| o.starts_with('L') || o == "In";
        let mut texts = vec![Vec::new(); row.operands.len()];
        for pass in [false, true] {
            for (i, operand) in row.operands.iter().enumerate() {
                if late(operand) == pass {
                    texts[i] = self.operand(row, operand)?
                }
            }
        }
        for mut text in texts {
            if !self.o.intel && row.has("ind") && !self.back {
                text.insert(0, Token::Text(Style::Text, "*".into()))
            }
            if !text.is_empty() {
                parts.push(text)
            }
        }
        if self.kind == Kind::Evex {
            self.decorate(row, &mut parts)
        }
        let mut name = self.name(row)?;
        if self.o.intel && row.has("att") {
            parts.clear()
        }
        self.predicate(row, &mut name, &mut parts);
        if self.bad {
            return Ok(self.failed());
        }
        if !self.o.intel && !row.has("asis") {
            parts.reverse()
        }
        name.push_str(self.around(row));
        let mut tokens = Vec::with_capacity(16);
        tokens.extend(self.unused());
        let form = if row.has("vex") {
            "{vex} "
        } else if self.kind == Kind::Evex && self.compact(row) {
            "{evex} "
        } else {
            ""
        };
        if name == "(bad)" {
            name.push(' ')
        } else if !parts.is_empty() {
            let before = form.len() + tokens.iter().map(width).sum::<usize>();
            while name.len() + before < 6 {
                name.push(' ')
            }
            name.push(' ')
        }
        let style = if name.starts_with("(bad)") {
            Style::Text
        } else {
            Style::Mnemonic
        };
        if style == Style::Text {
            tokens.push(Token::Text(Style::Mnemonic, "".into()))
        }
        name.insert_str(0, form);
        tokens.push(Token::Text(style, name.into()));
        for (i, part) in parts.into_iter().enumerate() {
            if i > 0 {
                tokens.push(Token::Text(Style::Text, ",".into()))
            }
            tokens.extend(part)
        }
        if let Some(target) = self.comment {
            tokens.push(Token::Text(Style::Comment, "        # ".into()));
            tokens.push(Token::Note(self.wrap(target)))
        }
        let kind = match self.opcode {
            0xe8 => BranchKind::Call,
            0xe9 | 0xeb => BranchKind::Jump,
            _ => BranchKind::Conditional,
        };
        Ok(Inst {
            size: self.at,
            tokens,
            branch: self.branch.map(|target| Branch { target, kind }),
        })
    }

    /// An address relative to the end of the instruction, whose size is now known.
    fn wrap(&self, target: u64) -> u64 {
        let target = target.wrapping_add(self.pc).wrapping_add(self.at as u64);
        if self.long() && !self.given(0x67) {
            target
        } else {
            target & 0xffff_ffff
        }
    }

    /// The words that prefixes put before a name, and the ending that they give it.
    fn around(&mut self, row: &'static Row) -> &'static str {
        let first = row.operands.first().copied().unwrap_or("");
        if self.kind != Kind::Legacy {
            return "";
        }
        let memory = self.modrm.is_none_or(|m| m < 0xc0);
        let conditional =
            matches!(self.opcode, 0x70..=0x7f | 0x80..=0x8f) && matches!(first, "Jb" | "Jz");
        let jump = conditional
            || matches!(first, "Jb" | "Jz") && matches!(self.opcode, 0xe8 | 0xe9 | 0xeb)
            || row.names[0].starts_with("ret")
            || row.has("ind") && first == "Es";
        let swap = matches!(self.opcode, 0x86 | 0x87) && row.names[0] == "xchg";
        if (swap || self.given(0xf0) && first.starts_with(['E', 'M']))
            && self.modrm.is_some_and(|m| m < 0xc0)
        {
            for (byte, word) in [(0xf2, "xacquire"), (0xf3, "xrelease")] {
                if self.selector() == byte && self.takes(byte) {
                    self.name_prefix(byte, word)
                }
            }
        } else if matches!(self.opcode, 0x88 | 0x89 | 0xc6 | 0xc7)
            && row.names[0] == "mov"
            && memory
        {
            if self.selector() == 0xf3 && self.takes(0xf3) {
                self.name_prefix(0xf3, "xrelease")
            }
        } else if jump && self.selector() == 0xf2 && self.takes(0xf2) {
            self.name_prefix(0xf2, "bnd")
        }
        if row.has("ind") && first == "Es" && self.long() && self.given(0x3e) && self.takes(0x3e) {
            self.name_prefix(0x3e, "notrack")
        }
        if self.given(0xf3) {
            let string = ["ins", "outs", "movs", "stos", "lods"];
            if string.contains(&row.names[0]) && self.takes(0xf3) {
                self.name_prefix(0xf3, "rep")
            }
        }
        if (conditional || matches!(self.opcode, 0xe0..=0xe3) && first == "Jb") && !self.o.intel {
            let ending = match (self.given(0x2e), self.given(0x3e)) {
                (true, false) => ",pn",
                (false, true) => ",pt",
                _ => return "",
            };
            self.use_segment();
            return ending;
        }
        ""
    }

    /// The name of the instruction, with what its size adds to it.
    fn name(&mut self, row: &'static Row) -> Result<String> {
        let unit = matches!(self.opcode, 0xdc | 0xde)
            && self.width == 2
            && self.modrm.is_some_and(|m| m >= 0xc0);
        let names = row.names[usize::from(if unit { !self.o.swapped } else { self.o.intel })];
        let first = row.operands.first().copied().unwrap_or("");
        let i = match names.bytes().filter(|b| *b == b';').count() {
            0 => 0,
            1 => usize::from(self.wide() && self.long()),
            _ if first.starts_with('J') => self.address_size().ilog2() as usize - 1,
            _ => self.operand_size().ilog2() as usize - 1,
        };
        let mut name = String::with_capacity(16);
        name.push_str(names.split(';').nth(i).unwrap_or_default());
        if name.contains('#') {
            name = name.replace('#', " ")
        }
        if self.given(0x9b) {
            self.takes(0x9b);
            let quiet = [
                "env", "stcw", "stsw", "save", "eni", "disi", "clex", "init", "setpm",
            ];
            if let Some(rest) = name
                .strip_prefix("fn")
                .filter(|n| quiet.iter().any(|q| n.contains(q)))
            {
                name = format!("f{rest}")
            }
        }
        let double = if self.o.intel { "d" } else { "l" };
        let letter = |size: usize| match size {
            1 => "b",
            2 => "w",
            4 => double,
            _ => "q",
        };
        let att = !self.o.intel;
        let normal = if self.o.data.unwrap_or(self.o.bits) == 16 {
            2
        } else {
            4
        };
        let memory = self.modrm.is_some_and(|m| m < 0xc0);
        for flag in &row.flags {
            match *flag {
                "s" | "s64"
                    if att && (memory && (*flag == "s" || self.long()) || self.o.suffix) =>
                {
                    let operand = row.operands.iter().find(|o| o.starts_with('E'));
                    let size = match operand.map_or(0, |o| o.as_bytes()[1]) {
                        b'b' => 1,
                        b'v' => self.operand_size(),
                        b'q' => 8,
                        b'y' if self.wide() && self.long() => 8,
                        _ => 4,
                    };
                    name.push_str(letter(size));
                }
                "str" if att => {
                    let string = row.operands.iter().find(|o| o.starts_with(['X', 'Y']));
                    let string = string.copied().unwrap_or("");
                    let size = self.string_size(string);
                    name.push_str(letter(size));
                }
                "w16" | "wq" => {
                    let size = if *flag == "wq" && first != "Es" && self.wide() {
                        8
                    } else if first == "Mp" {
                        self.short()
                    } else {
                        self.narrow()
                    };
                    let quiet = first == "Es" && !memory && !self.o.suffix
                        || !att
                            && (row.has("ind") || first == "Fv" || first == "Es" || first == "Ev");
                    let size = if self.o.suffix && self.long() && size == 4 && !row.has("far") {
                        8
                    } else {
                        size
                    };
                    if (size != normal || self.o.suffix) && !quiet {
                        name.push_str(letter(size))
                    }
                }
                "abs"
                    if self.long()
                        && !(row.operands[1] != "Iv" && self.given(0x67))
                        && (row.operands[1] != "Iv" || self.operand_size() == 8) =>
                {
                    name = "movabs".into()
                }
                "loop" if att && (self.given(0x67) || self.o.suffix) => {
                    let size = self.address_size();
                    name.push_str(letter(size))
                }
                "desc" if !self.long() => name.push_str(letter(self.narrow())),
                "env" if self.short() != normal || self.o.suffix => {
                    name.push(match (self.short(), att) {
                        (2, true) => 's',
                        (2, false) => 'w',
                        (_, true) => 'l',
                        _ => 'd',
                    })
                }
                "to" if att => name.push_str(letter(self.operand_size())),
                "xyz" if att && (self.o.suffix || memory && self.unit(row).is_none()) => {
                    let full = if memory || !self.e.broadcast {
                        self.e.length & 3
                    } else {
                        2
                    };
                    if first != "Vh" || full < 2 {
                        name.push(['x', 'y', 'z', 'z'][usize::from(full)])
                    }
                }
                "l" if self.o.suffix => name.push(if att { 'l' } else { 'd' }),
                "len" if self.o.suffix && self.long() && !self.wide() => name.push_str(double),
                "x64" if self.wide() => name.push_str("64"),
                _ => {}
            }
        }
        if self.o.suffix {
            self.sized(row, &mut name)
        }
        Ok(name)
    }

    /// What the suffix option adds: the size of the operands to the names that go without
    /// it, and a mark to the second way to encode a move between two registers.
    fn sized(&mut self, row: &'static Row, name: &mut String) {
        let map = match (self.kind, self.width) {
            (Kind::Legacy, 1) => 0,
            (Kind::Legacy, 2) => 1,
            (Kind::Legacy, 3) => 2,
            _ => 9,
        };
        let own = row.has("s") || row.has("s64");
        let register = self.modrm.is_some_and(|m| m >= 0xc0);
        let op = self.opcode;
        let other = match map {
            0 => matches!(op, 0x8a | 0x8b) || op < 0x40 && op & 6 == 2,
            2 => false,
            _ => {
                let moves = [
                    "bndmov", "movap", "movup", "movdq", "movq", "movs", "vmovap", "vmovup",
                    "vmovdq", "vmovq", "vmovs",
                ];
                matches!(op, 0x11 | 0x1b | 0x29 | 0x7f | 0xd6)
                    && moves.iter().any(|m| name.starts_with(m))
                    && !name.contains("2q")
                    && !name.contains("2dq")
            }
        };
        let counted = (op != 0x63 || !self.long())
            && !self.o.intel
            && match map {
                0 => {
                    !own && !row.has("str")
                        && !matches!(op, 0x98 | 0x99 | 0xd7)
                        && !matches!(row.names[0], "nop" | "pause" | "movsxd")
                }
                1 => {
                    op == 1 && row.reg == Some(4)
                        || matches!(op, 0 | 2 | 3 | 0x24 | 0x26 | 0x18..=0x23 | 0x40..=0x4f | 0xa3..=0xa5 | 0xab..=0xad | 0xaf..=0xb5 | 0xb8..=0xbd | 0xc0 | 0xc1 | 0xc3 | 0xff)
                }
                2 => {
                    matches!(op, 0x8a | 0x8b | 0xf0 | 0xf1) || op == 0xf6 && name.starts_with("ad")
                }
                _ => false,
            };
        // The bit operations on general registers.
        let bits = map == 9
            && !self.o.intel
            && matches!(op, 0x10 | 0xf0 | 0xf2 | 0xf3 | 0xf5..=0xf7)
            && !row.has("gk");
        let size = row.operands.iter().find_map(|o| match (o.as_bytes(), *o) {
            ([b'G' | b'B', b'd' | b'q' | b'y'], _) if bits => Some(if self.wide() && self.long() {
                8
            } else {
                self.narrow()
            }),
            _ if !counted || own || row.has("w16") || row.has("wq") => None,
            (_, "al") | ([b'E' | b'G' | b'Z', b'b', ..], _) => Some(1),
            _ if op == 0x63 => Some(self.operand_size()),
            (_, "Mw" | "Sw" | "Evw") => Some(if register { self.operand_size() } else { 2 }),
            (_, "Rmr") => Some(if self.long() { 8 } else { 4 }),
            (_, "Rx") => Some(self.operand_size()),
            (_, "Rw") => Some(self.narrow()),
            (_, "Ax") => Some(self.narrow()),
            (_, "Ma" | "Mp") => Some(self.short()),
            ([b'E' | b'G' | b'Z' | b'A' | b'R', b'v', ..], _) => Some(self.operand_size()),
            ([b'Z', b's', ..], _) => Some(self.stack_size()),
            ([b'M' | b'G', b'y', ..], _) => Some(match self.wide() && self.long() {
                true => 8,
                false if map == 1 => self.narrow(),
                false => 4,
            }),
            _ => None,
        });
        if let Some(size) = size {
            name.push_str(match size {
                1 => "b",
                2 => "w",
                4 => "l",
                _ => "q",
            })
        }
        if other && register {
            name.push_str(".s")
        }
    }

    /// Whether VEX could have said the same.
    fn compact(&self, row: &Row) -> bool {
        let e = &self.e;
        let memory = self.modrm.is_some_and(|m| m < 0xc0);
        if row.has("bare")
            || row.operands[0] == "gk"
            || e.mask != 0
            || e.zero
            || e.broadcast
            || e.length & 3 > 1
            || self.high
        {
            return false;
        }
        if row.has("evex") {
            return true;
        }
        let map = self.code[self.before + 1] & 7;
        table().rows(Kind::Vex, map, self.opcode).iter().any(|r| {
            r.need == row.need
                && r.names == row.names
                && r.lengths >> (e.length & 3) & 1 != 0
                && !(memory && r.operands.contains(&"Wxr"))
        })
    }

    /// The names that an immediate gives a comparison.
    fn predicate(&mut self, row: &'static Row, name: &mut String, parts: &mut Vec<Vec<Token>>) {
        const FLOAT: [&str; 32] = [
            "eq", "lt", "le", "unord", "neq", "nlt", "nle", "ord", "eq_uq", "nge", "ngt", "false",
            "neq_oq", "ge", "gt", "true", "eq_os", "lt_oq", "le_oq", "unord_s", "neq_us", "nlt_uq",
            "nle_uq", "ord_s", "eq_us", "nge_uq", "ngt_uq", "false_os", "neq_os", "ge_oq", "gt_oq",
            "true_us",
        ];
        const INTEGER: [&str; 8] = ["eq", "lt", "le", "", "neq", "nlt", "nle", ""];
        if row.operands.last() != Some(&"Ib") {
            return;
        }
        let value = usize::from(self.code[self.at - 1]);
        let own = row.names[0];
        let float = |r: &&str| {
            matches!(
                &r[..r.len().min(2)],
                "ps" | "pd" | "ss" | "sd" | "ph" | "sh" | "bf"
            )
        };
        let split = |stem: &str| own.strip_prefix(stem).filter(float);
        let (word, stem, rest) = if let Some(rest) = split("cmp") {
            (FLOAT[..8].get(value), "cmp", rest)
        } else if let Some(rest) = split("vcmp") {
            (FLOAT.get(value), "vcmp", rest)
        } else if let Some(rest) = own.strip_prefix("vpcmp").filter(|r| r.len() < 3) {
            (INTEGER.get(value).filter(|w| !w.is_empty()), "vpcmp", rest)
        } else if let Some(rest) = own.strip_prefix("vpcom").filter(|r| r.len() < 3) {
            const AMD: [&str; 8] = ["lt", "le", "gt", "ge", "eq", "neq", "false", "true"];
            (AMD.get(value), "vpcom", rest)
        } else if let Some(stem) = own.strip_suffix("clmulqdq") {
            let i = match value {
                0..=3 => Some(value),
                16 | 17 => Some(value - 14),
                _ => None,
            };
            let words = ["lqlq", "hqlq", "lqhq", "hqhq"];
            if let Some(i) = i {
                *name = format!("{stem}clmul{}dq", words[i]);
                parts.pop();
            }
            return;
        } else {
            return;
        };
        if let Some(word) = word {
            // The type of BF16 comes after the comparison, without its letters.
            let rest = if rest == "bf16" { "16" } else { rest };
            let stem = if rest == "16" { "vcmpbf" } else { stem };
            *name = format!("{stem}{word}{rest}");
            parts.pop();
        }
    }

    /// The masks and the rounding of EVEX.
    fn decorate(&mut self, row: &'static Row, parts: &mut Vec<Vec<Token>>) {
        let register = |s: String| Token::Text(Style::Register, s.into());
        let text = |s: &'static str| Token::Text(Style::Text, s.into());
        let sign = if self.o.intel { "" } else { "%" };
        if self.e.mask != 0 {
            if let Some(first) = parts.first_mut() {
                first.push(text("{"));
                first.push(register(format!("{sign}k{}", self.e.mask)));
                first.push(text("}"));
            }
        }
        if self.e.zero {
            if let Some(first) = parts.first_mut() {
                first.push(text("{z}"))
            }
        }
        if self.e.broadcast && self.modrm.is_some_and(|m| m >= 0xc0) {
            let word = if row.has("er") {
                ["{rn-sae}", "{rd-sae}", "{ru-sae}", "{rz-sae}"][usize::from(self.e.length & 3)]
            } else if row.has("sae") {
                "{sae}"
            } else {
                ROUND_BAD[usize::from(self.e.length & 3)]
            };
            let at = row
                .operands
                .iter()
                .position(|o| *o == "Ib" || !self.o.intel && o.starts_with('E'))
                .unwrap_or(parts.len());
            if self.o.intel {
                if let Some(part) = parts.get_mut(at.wrapping_sub(1)) {
                    part.push(text(word))
                }
            } else {
                parts.insert(at, vec![text(word)])
            }
        }
    }

    /// 3DNow!, whose opcode is the last byte.
    fn amd(&mut self) -> Result<Inst> {
        static ROW: std::sync::OnceLock<Row> = std::sync::OnceLock::new();
        let row = ROW.get_or_init(|| Row {
            need: Need::Any,
            w: None,
            lengths: 255,
            reg: None,
            rm: None,
            memory: None,
            long: None,
            relative: false,
            names: ["", ""],
            operands: vec!["Px", "Qxq"],
            flags: vec![],
        });
        const NAMES: [(u8, &str); 24] = [
            (0x0c, "pi2fw"),
            (0x0d, "pi2fd"),
            (0x1c, "pf2iw"),
            (0x1d, "pf2id"),
            (0x8a, "pfnacc"),
            (0x8e, "pfpnacc"),
            (0x90, "pfcmpge"),
            (0x94, "pfmin"),
            (0x96, "pfrcp"),
            (0x97, "pfrsqrt"),
            (0x9a, "pfsub"),
            (0x9e, "pfadd"),
            (0xa0, "pfcmpgt"),
            (0xa4, "pfmax"),
            (0xa6, "pfrcpit1"),
            (0xa7, "pfrsqit1"),
            (0xaa, "pfsubr"),
            (0xae, "pfacc"),
            (0xb0, "pfcmpeq"),
            (0xb4, "pfmul"),
            (0xb6, "pfrcpit2"),
            (0xb7, "pmulhrw"),
            (0xbb, "pswapd"),
            (0xbf, "pavgusb"),
        ];
        self.takes(0x66);
        let inst = self.write(row)?;
        let last = self.byte()?;
        let Some((_, name)) = NAMES.iter().find(|(b, _)| *b == last) else {
            self.width = 1;
            let mut bad = self.failed();
            for t in &mut bad.tokens {
                if let Token::Text(style @ Style::Text, _) = t {
                    *style = Style::Mnemonic
                }
            }
            bad.tokens.retain(|t| width(t) > 0);
            return Ok(bad);
        };
        let mut tokens = inst.tokens;
        for t in &mut tokens {
            let Token::Text(Style::Mnemonic, s) = t else {
                continue;
            };
            if s.trim().is_empty() {
                let wide = s.len() - 1;
                *s = format!("{name:<wide$} ").into()
            }
        }
        Ok(Inst {
            size: self.at,
            tokens,
            branch: None,
        })
    }
}
