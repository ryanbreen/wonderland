//! The operands, as the letters of the table name them. The first letter tells where an
//! operand is, and those after it tell its size:
//!
//! - E is what ModRM names, a register or memory; G is its reg field; R is E as a
//!   register; M is E as memory; B is VEX.vvvv; Z is in the opcode; A is the accumulator.
//! - V, W, and H are the same three places with vector registers, U is memory with a
//!   vector index, and L is the register in an immediate.
//! - P and Q are the MMX registers, which with an x are XMM registers after a 66 prefix.
//! - g, h, and w before k and G, H, and W before t are masks and tiles.
//! - I is an immediate, J an address relative to the next instruction, O an address
//!   without ModRM, F a far address, and X and Y what a string instruction reads and writes.
//!
//! Sizes are b, w, d, q, t, o, Y, and Z for 1, 2, 4, 8, 10, 16, 32, and 64 bytes, v and z
//! for the operand size, y for 4 or 8, s for what the stack takes, m for a full register,
//! p for a far address, n for none, and x, h, f, and e for the vector length, its half,
//! its fourth, and its eighth.
use super::*;
use std::borrow::Cow;

pub fn rex(byte: u8) -> String {
    let mut name = String::from("rex");
    for (bit, letter) in [(8, 'W'), (4, 'R'), (2, 'X'), (1, 'B')] {
        if byte & bit != 0 {
            if name.len() == 3 {
                name.push('.')
            }
            name.push(letter)
        }
    }
    name
}

/// The general registers of each size.
const GENERAL: [[&str; 16]; 4] = [
    [
        "%al", "%cl", "%dl", "%bl", "%spl", "%bpl", "%sil", "%dil", "%r8b", "%r9b", "%r10b",
        "%r11b", "%r12b", "%r13b", "%r14b", "%r15b",
    ],
    [
        "%ax", "%cx", "%dx", "%bx", "%sp", "%bp", "%si", "%di", "%r8w", "%r9w", "%r10w", "%r11w",
        "%r12w", "%r13w", "%r14w", "%r15w",
    ],
    [
        "%eax", "%ecx", "%edx", "%ebx", "%esp", "%ebp", "%esi", "%edi", "%r8d", "%r9d", "%r10d",
        "%r11d", "%r12d", "%r13d", "%r14d", "%r15d",
    ],
    [
        "%rax", "%rcx", "%rdx", "%rbx", "%rsp", "%rbp", "%rsi", "%rdi", "%r8", "%r9", "%r10",
        "%r11", "%r12", "%r13", "%r14", "%r15",
    ],
];
const LOW: [&str; 8] = ["ax", "cx", "dx", "bx", "sp", "bp", "si", "di"];
const SEGMENTS: [&str; 6] = ["es", "cs", "ss", "ds", "fs", "gs"];

fn text(s: impl Into<Cow<'static, str>>) -> Token {
    Token::Text(Style::Text, s.into())
}
/// A register that an instruction may not name again.
fn repeated(out: &mut [Token]) {
    if let Some(Token::Text(_, name)) = out.last_mut() {
        name.to_mut().push_str("/(bad)")
    }
}
fn immediate(s: impl Into<Cow<'static, str>>) -> Token {
    Token::Text(Style::Immediate, s.into())
}

impl Decoder<'_> {
    /// A register by its name in AT&T syntax.
    fn fixed(&self, name: &'static str) -> Token {
        let name = if self.o.intel { &name[1..] } else { name };
        Token::Text(Style::Register, name.into())
    }
    fn register(&self, name: &str) -> Token {
        let mut text = String::with_capacity(8);
        if !self.o.intel {
            text.push('%')
        }
        text.push_str(name);
        Token::Text(Style::Register, text.into())
    }
    fn general(&mut self, n: u8, size: usize) -> Token {
        if size == 1 && matches!(n, 4..=7) {
            if self.rex != 0 {
                self.rex_used |= 0x40
            } else if self.kind == Kind::Legacy {
                return self.fixed(["%ah", "%ch", "%dh", "%bh"][usize::from(n - 4)]);
            }
        }
        let list = &GENERAL[match size {
            1 => 0,
            2 => 1,
            4 => 2,
            _ => 3,
        }];
        match list.get(usize::from(n)) {
            Some(name) => self.fixed(name),
            None => {
                let end = ["b", "w", "d", ""][match size {
                    1 => 0,
                    2 => 1,
                    4 => 2,
                    _ => 3,
                }];
                self.register(&format!("r{n}{end}"))
            }
        }
    }
    /// A vector register of a size in bytes.
    fn vector(&mut self, n: u8, size: usize) -> Token {
        const LOW: [&str; 16] = [
            "%xmm0", "%xmm1", "%xmm2", "%xmm3", "%xmm4", "%xmm5", "%xmm6", "%xmm7", "%xmm8",
            "%xmm9", "%xmm10", "%xmm11", "%xmm12", "%xmm13", "%xmm14", "%xmm15",
        ];
        if let Some(name) = LOW.get(usize::from(n)).filter(|_| !matches!(size, 32 | 64)) {
            return self.fixed(name);
        }
        let letter = match size {
            32 => 'y',
            64 => 'z',
            _ => 'x',
        };
        self.high |= n > 15;
        self.register(&format!("{letter}mm{n}"))
    }
    fn reg(&mut self) -> Result<u8> {
        self.rex_used |= 4;
        Ok(self.modrm()? >> 3 & 7 | self.e.r)
    }
    fn rm(&mut self) -> Result<u8> {
        self.rex_used |= 1;
        Ok(self.modrm()? & 7 | self.e.b)
    }

    /// The size that a letter stands for, in bytes. Zero is none.
    fn size(&mut self, letter: u8) -> usize {
        let length = match self.e.length & 3 {
            _ if self.kind == Kind::Legacy => 16,
            _ if self.e.broadcast && self.modrm.is_some_and(|m| m >= 0xc0) => 64,
            l => 16 << l,
        };
        match letter {
            b'b' => 1,
            b'w' => 2,
            b'd' => 4,
            b'q' => 8,
            b't' => 10,
            b'o' => 16,
            b'Y' => 32,
            b'Z' => 64,
            b'v' => self.operand_size(),
            b'z' => self.narrow(),
            b's' => self.stack_size(),
            b'y' if self.wide() && self.long() => 8,
            b'y' => 4,
            b'm' if self.kind != Kind::Legacy => length.max(16) >> u32::from(length == 16),
            b'm' | b'A' if self.long() => 8,
            b'A' if self.o.bits == 16 => 2,
            b'm' | b'A' => 4,
            b'p' if self.opcode != 0xff && !(self.o.intel && self.given(0x66)) => self.narrow() + 2,
            b'p' => self.short() + 2,
            // BOUND takes two.
            b'a' => self.operand_size() * 2,
            b'x' => length,
            b'h' => length / 2,
            b'f' => length / 4,
            b'e' => length / 8,
            _ => 0,
        }
    }
    pub fn string_size(&mut self, operand: &str) -> usize {
        match operand.as_bytes().get(1) {
            Some(_) if self.opcode & 1 == 0 => 1,
            Some(b'i') => self.narrow(),
            _ => self.operand_size(),
        }
    }

    pub fn operand(&mut self, row: &'static Row, code: &'static str) -> Result<Vec<Token>> {
        let c = code.as_bytes();
        let (class, size) = (c[0], c.get(1).copied().unwrap_or(0));
        let last = c.last().copied().unwrap_or(0);
        if self.modrm.is_none()
            && matches!(
                class,
                b'E' | b'G' | b'R' | b'M' | b'V' | b'W' | b'U' | b'Q' | b'P' | b'S'
            )
            || self.modrm.is_none() && matches!((class, size), (b'g' | b'w', b'k'))
        {
            self.modrm()?;
        }
        let memory = self.modrm.is_some_and(|m| m < 0xc0);
        Ok(match (class, size) {
            (b'g', b'k') => vec![self.mask(true)?],
            (b'h', b'k') => {
                let n = self.e.vector;
                vec![self.register(&format!("k{}", n & 7))]
            }
            (b'w', b'k') if memory && c.len() == 2 => {
                self.at = self.before + self.width;
                vec![text("(bad)")]
            }
            (b'w', b'k') if memory => self.memory(row, last)?,
            (b'w', b'k') => vec![self.mask(false)?],
            (b'W', b't') if memory => self.wrong(),
            (b'G' | b'H' | b'W', b't') => {
                // The three tiles of an operation have to differ.
                let all = [self.reg()?, self.e.vector, self.rm()?];
                let n = all[usize::from(class != b'G') + usize::from(class == b'W')];
                let twice = all.iter().filter(|other| **other == n).count() > 1;
                let mut out = vec![self.register(&format!("tmm{}", n & 7))];
                if twice && row.operands.len() == 3 && self.kind == Kind::Vex {
                    repeated(&mut out)
                }
                out
            }
            (b'b', b'g') => {
                let n = self.reg()?;
                self.bound(n)
            }
            // The bounds of MPX have no 16-bit addresses.
            (b'M' | b'E' | b'W', _)
                if memory
                    && self.map == 1
                    && matches!(self.opcode, 0x1a | 0x1b)
                    && self.address_size() == 2 =>
            {
                if self.selector() == 0 {
                    self.memory(row, last)?;
                }
                vec![text("(bad)")]
            }
            (b'W', b'b') if self.opcode == 0x1a || self.opcode == 0x1b => {
                if memory {
                    return self.memory(row, b'n');
                }
                let n = self.rm()?;
                self.bound(n)
            }
            (b'c', b'r') => {
                let n = self.reg()?;
                vec![self.register(&format!("cr{n}"))]
            }
            (b't', b'r') => {
                let n = self.reg()?;
                vec![self.register(&format!("tr{n}"))]
            }
            (b'd', b'r') => {
                let n = self.reg()?;
                let name = if self.o.intel { "dr" } else { "db" };
                let sign = if self.o.intel { "" } else { "%" };
                vec![text(format!("{sign}{name}{n}"))]
            }
            (b'x', b'0') => vec![self.register("xmm0")],
            (b'!', _) => self.wrong(),
            (b's', b't') => vec![self.register("st")],
            (b's', b'i') => {
                let n = self.modrm()? & 7;
                vec![self.register(&format!("st({n})"))]
            }
            (b'm', b'a') => {
                let size = self.address_size();
                vec![self.general(0, size)]
            }
            (b'd', b'x') if matches!(self.opcode, 0x6c..=0x6f | 0xec..=0xef) => {
                if self.o.intel {
                    vec![self.register("dx")]
                } else {
                    vec![text("(%dx)")]
                }
            }
            (b'a'..=b'z', _) if self.opcode == 1 && self.modrm == Some(0xc9) => {
                vec![text(format!("%{code}"))]
            }
            (b'a'..=b'z', _) => vec![self.register(code)],
            (b'E', _) if memory => self.memory(row, last)?,
            (b'R', _) if memory && last != b'r' => self.wrong(),
            (b'E' | b'R', b'x') => {
                // The 16-bit registers of LLDT and others have the name of the full one.
                let (n, size) = (self.rm()?, self.operand_size());
                vec![self.general(n, size)]
            }
            (b'E' | b'R', _) => {
                let (n, size) = (self.rm()?, self.size(size));
                vec![self.general(n, size)]
            }
            (b'M', _) if !memory => self.wrong(),
            // The address of a tile needs a SIB byte.
            (b'M', _)
                if self.kind == Kind::Vex
                    && matches!(self.opcode, 0x4a | 0x4b)
                    && self.modrm()? & 7 != 4 =>
            {
                self.wrong();
                self.at += 1;
                vec![text("(bad)")]
            }
            (b'M', _) => self.memory(row, last)?,
            (b'N', _) if memory => self.memory(row, last)?,
            (b'G', _) => {
                let (n, size) = (self.reg()?, self.size(size));
                vec![self.general(n, size)]
            }
            (b'B', _) => {
                let (n, size) = (self.e.vector, self.size(size));
                vec![self.general(n, size)]
            }
            (b'Z', _) => {
                self.rex_used |= 1;
                let (n, size) = (self.opcode & 7 | self.e.b, self.size(size));
                vec![self.general(n, size)]
            }
            (b'A', b'x') => {
                let size = self.narrow();
                vec![self.general(0, size)]
            }
            (b'A', _) => {
                let size = self.size(size);
                vec![self.general(0, size)]
            }
            (b'S', _) => {
                let n = usize::from(self.modrm()? >> 3 & 7);
                vec![self.register(SEGMENTS.get(n).unwrap_or(&"?"))]
            }
            (b'P', x) => {
                let n = self.modrm()? >> 3 & 7;
                if x == b'x' && self.given(0x66) {
                    let n = self.reg()?;
                    return Ok(vec![self.vector(n, 16)]);
                }
                vec![self.register(&format!("mm{n}"))]
            }
            (b'Q', x) => {
                let wide = x == b'x' && self.given(0x66);
                if last == b'r' && memory {
                    self.bad |= wide;
                    return Ok(self.wrong());
                }
                if memory {
                    return self.memory(row, if wide { b'o' } else { last });
                }
                if wide {
                    let n = self.rm()?;
                    return Ok(vec![self.vector(n, 16)]);
                }
                let n = self.modrm()? & 7;
                vec![self.register(&format!("mm{n}"))]
            }
            (b'V', _) => {
                let (n, size) = (self.reg()?, self.size(size).max(16));
                let mut out = vec![self.vector(n, size)];
                if self.gathered(row)?[0] {
                    repeated(&mut out)
                }
                out
            }
            (b'H', _) => {
                let (n, size) = (self.e.vector, self.size(size).max(16));
                let mut out = vec![self.vector(n, size)];
                if self.gathered(row)?[2] {
                    repeated(&mut out)
                }
                out
            }
            (b'W', _) if memory && last != b'r' => self.memory(row, last)?,
            (b'W', _) => {
                if memory {
                    return Ok(self.wrong());
                }
                let mut n = self.rm()?;
                if self.kind == Kind::Evex {
                    n = n & 15 | (self.e.x & 8) << 1
                }
                let size = self.size(size).max(16);
                vec![self.vector(n, size)]
            }
            (b'U', _) => {
                if !memory {
                    return Ok(self.wrong());
                }
                // An element, not an index.
                let element = if self.e.w { b'q' } else { b'd' };
                let mut out = self.memory(row, element)?;
                if self.gathered(row)?[1] {
                    repeated(&mut out)
                }
                out
            }
            (b'L', _) => {
                let mut n = self.peek()? >> 4;
                if !self.long() {
                    n &= 7
                }
                // A register alone takes the whole byte.
                self.at += 1;
                let size = self.size(size);
                vec![self.vector(n, size)]
            }
            (b'I', b'n') => {
                let low = self.code[self.at - 1] & 15;
                let sign = if self.o.intel { "" } else { "$" };
                vec![immediate(sign), immediate(format!("{low:#x}"))]
            }
            (b'I', _) => self.number_of(size)?,
            (b'J', _) => {
                let width = if size == b'b' {
                    1
                } else if self.long() {
                    self.narrow()
                } else {
                    self.operand_size()
                };
                let offset = self.signed(width)?;
                let mut target = self.pc.wrapping_add(self.at as u64).wrapping_add(offset);
                if !self.long() {
                    target &= 0xffff_ffff
                }
                if self.o.bits == 16 && width == 2 {
                    // The rest of the address is where the segment is.
                    target = target & 0xffff | self.pc & !0xffff
                } else if width == 2 {
                    target &= 0xffff
                }
                self.branch = Some(target);
                vec![Token::Target(target)]
            }
            (b'O', _) => {
                let width = if self.long() && !self.given(0x67) {
                    8
                } else {
                    self.address_size()
                };
                let at = self.number(width)?;
                let mut out = Vec::new();
                self.unuse_address();
                if self.o.intel && self.o.suffix {
                    let size = self.string_size("Ov");
                    out.push(text(Self::pointer(size)))
                }
                self.segment(&mut out, true);
                out.push(immediate(format!("{at:#x}")));
                out
            }
            (b'F', _) => {
                let width = self.operand_size();
                let (at, segment) = (self.number(width)?, self.number(2)?);
                if self.o.intel {
                    vec![text(format!("{segment:#x}:{at:#x}"))]
                } else {
                    vec![text(format!("${segment:#x},${at:#x}"))]
                }
            }
            (b'X' | b'Y', _) => self.string(class, code),
            _ => vec![],
        })
    }

    /// An operand that has to be in memory, or in a register, and is not.
    fn wrong(&mut self) -> Vec<Token> {
        self.back = true;
        self.at = self.before
            + if self.kind == Kind::Legacy {
                1
            } else {
                self.width
            };
        vec![text("(bad)")]
    }
    fn bound(&mut self, n: u8) -> Vec<Token> {
        if n > 3 {
            return vec![text("(bad)")];
        }
        vec![self.register(&format!("bnd{n}"))]
    }

    fn mask(&mut self, reg: bool) -> Result<Token> {
        let n = if reg { self.reg()? } else { self.rm()? };
        if reg {
            self.bad |= n > 7
        }
        Ok(self.register(&format!("k{}", n & 7)))
    }

    fn number_of(&mut self, size: u8) -> Result<Vec<Token>> {
        let (value, width) = match size {
            b'1' => (1, 8),
            b'b' => (self.number(1)?, 8),
            b'w' => (self.number(2)?, 8),
            b's' => (self.signed(1)?, self.operand_size()),
            b'p' => (self.signed(1)?, self.stack_size()),
            b'q' => {
                let size = self.stack_size();
                (self.signed(size.min(4))?, size)
            }
            b'd' => (self.number(4)?, 4),
            b'v' => {
                let size = self.operand_size();
                (self.number(size)?, 8)
            }
            _ => {
                let size = self.operand_size();
                (self.signed(size.min(4))?, size)
            }
        };
        if size == b'1' {
            let sign = if self.o.intel { "" } else { "$" };
            return Ok(vec![immediate(format!("{sign}1"))]);
        }
        let value = value & u64::MAX >> (64 - 8 * width);
        let mut out = Vec::new();
        if !self.o.intel {
            out.push(immediate("$"))
        }
        out.push(immediate(format!("{value:#x}")));
        Ok(out)
    }

    /// The segment that a prefix names. In 64-bit code only FS and GS count.
    fn segment(&mut self, out: &mut Vec<Token>, always: bool) {
        let long = self.long();
        let found = self.prefixes.iter().rfind(|p| match p.byte {
            0x64 | 0x65 => true,
            0x26 | 0x2e | 0x36 | 0x3e => !long,
            _ => false,
        });
        let name = match found {
            Some(p) => {
                let byte = p.byte;
                self.use_segment();
                match byte {
                    0x26 => "%es",
                    0x2e => "%cs",
                    0x36 => "%ss",
                    0x3e => "%ds",
                    0x64 => "%fs",
                    _ => "%gs",
                }
            }
            None if always && self.o.intel => "%ds",
            None => return,
        };
        out.push(self.fixed(name));
        out.push(text(":"));
    }

    fn pointer(size: usize) -> &'static str {
        match size {
            1 => "BYTE PTR ",
            2 => "WORD PTR ",
            4 => "DWORD PTR ",
            6 => "FWORD PTR ",
            8 => "QWORD PTR ",
            10 => "TBYTE PTR ",
            16 => "XMMWORD PTR ",
            32 => "YMMWORD PTR ",
            64 => "ZMMWORD PTR ",
            _ => "",
        }
    }

    /// Whether the destination, the index, and the mask of a gather instruction are
    /// registers that another of them is too.
    fn gathered(&mut self, row: &'static Row) -> Result<[bool; 3]> {
        if self.kind == Kind::Legacy || !row.operands.get(1).is_some_and(|o| o.starts_with('U')) {
            return Ok([false; 3]);
        }
        let m = self.modrm()?;
        let sib = self
            .code
            .get(self.before + self.width + 1)
            .copied()
            .unwrap_or(0);
        let index = sib >> 3 & 7 | self.e.x & 8;
        let reg = self.reg()?;
        if self.kind == Kind::Evex {
            let index = index | self.e.vector & 16;
            let same = m & 7 == 4 && reg == index;
            return Ok([same && self.o.intel || self.e.mask == 0, same, false]);
        }
        let mask = self.e.vector;
        let (a, b, c) = (
            reg == index && m & 7 == 4,
            reg == mask,
            index == mask && m & 7 == 4,
        );
        Ok([a || b, a || c, b || c])
    }

    /// What a string instruction reads or writes: X is DS:rSI, and Y is ES:rDI.
    fn string(&mut self, class: u8, code: &str) -> Vec<Token> {
        let mut out = Vec::new();
        let table = code == "Xl";
        if self.o.intel {
            let size = if table { 1 } else { self.string_size(code) };
            out.push(text(Self::pointer(size)));
        }
        if class == b'Y' {
            out.push(self.register("es"));
            out.push(text(":"));
        } else {
            let before = out.len();
            if self.long() {
                // These name nothing in 64-bit code, but this operand takes them.
                self.use_segment()
            }
            self.segment(&mut out, false);
            if out.len() == before {
                out.push(self.register("ds"));
                out.push(text(":"));
            }
        }
        let size = self.address_size();
        let n = match class {
            b'Y' => 7,
            _ if table => 3,
            _ => 6,
        };
        out.push(text(if self.o.intel { "[" } else { "(" }));
        out.push(self.general(n, size));
        out.push(text(if self.o.intel { "]" } else { ")" }));
        out
    }

    fn unuse_address(&mut self) {
        for p in self.prefixes.iter_mut().filter(|p| p.byte == 0x67) {
            p.used = false
        }
    }

    /// How many bytes one unit of a one-byte displacement is (volume 2, section 2.7.5).
    fn scale(&mut self, row: &'static Row, size: usize) -> u64 {
        if self.kind != Kind::Evex {
            return 1;
        }
        for (flag, n) in [("n1", 1), ("n2", 2), ("n4", 4), ("n8", 8)] {
            if row.has(flag) {
                return n;
            }
        }
        self.unit(row).unwrap_or(size.max(1)) as u64
    }
    /// The size of the element that an EVEX instruction broadcasts, if it does.
    pub fn unit(&self, row: &'static Row) -> Option<usize> {
        if !self.e.broadcast {
            return None;
        }
        [("b16", 2), ("b32", 4), ("b64", 8)]
            .iter()
            .find(|(flag, _)| row.has(flag))
            .map(|(_, n)| *n)
            .or_else(|| {
                // What an instruction that takes no such operand would take.
                let full = row.operands.contains(&"Wxx") && !row.names[0].starts_with("vmov");
                full.then_some(if self.e.w { 8 } else { 4 })
            })
    }

    fn memory(&mut self, row: &'static Row, letter: u8) -> Result<Vec<Token>> {
        let size = self.size(letter);
        let m = self.modrm()?;
        let unit = self.unit(row);
        let scale = self.scale(row, size);
        let vector = row
            .operands
            .iter()
            .find(|o| o.starts_with('U'))
            .map(|o| self.size(o.as_bytes()[1]).max(16));
        let wide = self.address_size();
        let (mode, low) = (m >> 6, m & 7);
        let mut parts: Vec<Token> = Vec::new();
        let mut shift = None;
        let mut index = None;
        let mut base = None;
        let mut offset;
        let mut relative = false;
        if wide == 2 {
            const PAIRS: [(u8, Option<u8>); 8] = [
                (3, Some(6)),
                (3, Some(7)),
                (5, Some(6)),
                (5, Some(7)),
                (6, None),
                (7, None),
                (5, None),
                (3, None),
            ];
            let (first, second) = PAIRS[usize::from(low)];
            if (mode, low) == (0, 6) {
                offset = Some(self.signed(2)?)
            } else {
                let sign = if self.o.intel { "" } else { "%" };
                let name = |n: u8| text(format!("{sign}{}", LOW[usize::from(n)]));
                base = Some(name(first));
                index = second.map(name);
                offset = match mode {
                    1 => Some(self.signed(1)?.wrapping_mul(scale)),
                    2 => Some(self.signed(2)?),
                    _ => None,
                }
            }
        } else {
            let mut n = low;
            self.rex_used |= 1;
            if low == 4 {
                let sib = self.byte()?;
                n = sib & 7;
                self.rex_used |= 2;
                // With an address, the fourth bit of the index is where X4 is.
                let i = sib >> 3 & 7
                    | if vector.is_some() {
                        self.e.x & 15
                    } else {
                        self.e.x
                    };
                let power = sib >> 6;
                if let Some(size) = vector {
                    let i = i | ((self.e.vector & 16) * u8::from(self.kind == Kind::Evex));
                    index = Some(self.vector(i, size));
                    shift = Some(power);
                } else if i != 4 {
                    index = Some(self.general(i, wide));
                    shift = Some(power);
                } else if power != 0
                    || n != 4 && !(n == 5 && mode == 0 && (wide == 8 || self.address_bits() == 16))
                {
                    let name = if wide == 8 { "riz" } else { "eiz" };
                    index = Some(self.register(name));
                    shift = Some(power);
                }
            } else if vector.is_some() {
                // A vector index needs a SIB byte.
                let word = if self.o.intel {
                    Self::pointer(size)
                } else {
                    ""
                };
                return Ok(vec![text(word), text("(bad)")]);
            }
            if n == 5 && mode == 0 {
                offset = Some(self.signed(4)?);
                if low == 5 && self.long() {
                    relative = true;
                    let name = if wide == 8 { "rip" } else { "eip" };
                    base = Some(self.register(name))
                }
            } else {
                base = Some(self.general(n | self.e.b, wide));
                offset = match mode {
                    1 => Some(self.signed(1)?.wrapping_mul(scale)),
                    2 => Some(self.signed(4)?),
                    _ => None,
                }
            }
        }
        if relative {
            self.comment = offset
        }
        let bare = base.is_none() && index.is_none();
        let zero = base.is_none()
            && index.is_some()
            && low == 4
            && wide == 4
            && self
                .code
                .get(self.before + self.width + 1)
                .is_some_and(|sib| sib >> 3 & 7 == 4);
        if (bare || zero) && self.address_bits() == 16 && wide == 4 {
            // The size of the address shows in nothing.
            self.unuse_address()
        }
        if self.o.intel {
            match unit {
                Some(n) => {
                    let word = ["", "WORD BCST ", "DWORD BCST ", "QWORD BCST "];
                    parts.push(text(word[n.ilog2() as usize]));
                }
                None if self.kind == Kind::Evex && self.e.broadcast => {}
                None => {
                    let name = if letter == b'O' {
                        "OWORD PTR "
                    } else {
                        Self::pointer(size)
                    };
                    if !name.is_empty() {
                        parts.push(text(name))
                    }
                }
            }
        }
        self.segment(&mut parts, bare);
        let mask = if wide == 8 {
            u64::MAX
        } else {
            u64::MAX >> (64 - 8 * wide)
        };
        let number = |v: u64| {
            let negative = (v as i64) < 0;
            let sign = if negative { "-" } else { "" };
            (sign, format!("{:#x}", (v as i64).unsigned_abs()))
        };
        if self.o.intel {
            if bare {
                parts.push(immediate(format!("{:#x}", offset.unwrap_or(0) & mask)));
                self.spread(row, unit, (size, letter), &mut parts);
                return Ok(parts);
            }
            parts.push(text("["));
            let both = base.is_some() && index.is_some();
            parts.extend(base);
            if both {
                parts.push(text("+"))
            }
            parts.extend(index);
            if let Some(power) = shift {
                parts.push(text("*"));
                parts.push(immediate(format!("{}", 1 << power)))
            }
            if let Some(v) = offset.filter(|_| relative) {
                parts.push(text("+"));
                parts.push(immediate(format!("{:#x}", v & mask)))
            } else if let Some(v) = offset {
                let (sign, value) = number(v);
                parts.push(text(if sign.is_empty() { "+" } else { "-" }));
                parts.push(immediate(value))
            }
            parts.push(text("]"));
            self.spread(row, unit, (size, letter), &mut parts);
            return Ok(parts);
        }
        if bare {
            let at = offset.unwrap_or(0);
            let (sign, value) = number(at);
            if wide == 2 && !sign.is_empty() {
                parts.push(immediate(sign));
                parts.push(immediate(value));
            } else {
                parts.push(immediate(format!("{:#x}", at & mask)))
            }
        } else {
            if zero && self.long() {
                offset = offset.map(|v| v & mask)
            }
            if let Some(v) = offset {
                let (sign, value) = number(v);
                if !sign.is_empty() {
                    parts.push(immediate(sign))
                }
                parts.push(immediate(value))
            }
            parts.push(text("("));
            parts.extend(base);
            if index.is_some() {
                parts.push(text(","));
                parts.extend(index);
                if let Some(power) = shift {
                    parts.push(text(","));
                    parts.push(immediate(format!("{}", 1 << power)))
                }
            }
            parts.push(text(")"));
        }
        self.spread(row, unit, (size, letter), &mut parts);
        Ok(parts)
    }

    /// How often an element in memory counts.
    fn spread(
        &self,
        row: &Row,
        unit: Option<usize>,
        (size, letter): (usize, u8),
        parts: &mut Vec<Token>,
    ) {
        match unit {
            Some(n)
                if !self.o.intel
                    || row.has("xyz") && !(self.e.length & 3 > 1 && row.operands[0] == "Vh") =>
            {
                parts.push(text(format!("{{1to{}}}", size / n)))
            }
            None if self.kind == Kind::Evex && self.e.broadcast => {
                // An instruction that takes no such operand.
                parts.push(if self.e.w && letter != b'q' && !self.o.intel {
                    text(format!("{{1to{}}}", 2 << (self.e.length & 3)))
                } else {
                    text("{bad}")
                })
            }
            _ => {}
        }
    }
}
