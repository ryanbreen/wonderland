//! The methods of PKZIP 1: shrinking and imploding, APPNOTE §§5.1 and 5.3.
//! Neither marks its end, so the size in the archive says when to stop.
use super::deflate64::{Bits, Window};
use super::*;
use std::io::BufRead;

fn corrupt() -> io::Error {
    bad("invalid compressed data")
}

/// The codes of a shrunk member: 256 stands for a command.
const CODES: usize = 1 << 13;
const COMMAND: usize = 256;
/// No string has this code. A command is no part of a string.
const FREE: u16 = COMMAND as u16;

/// A string is a shorter one and a byte.
struct Strings {
    prefix: Vec<u16>,
    last: Vec<u8>,
    /// Where to look for a free code.
    next: usize,
}
impl Strings {
    /// The next free code, or none if all have a string.
    fn free(&mut self) -> Option<usize> {
        self.next += self.prefix[self.next..]
            .iter()
            .take_while(|&&p| p != FREE)
            .count();
        (self.next < CODES).then_some(self.next)
    }
    /// Give up the strings that begin no other one.
    fn clear(&mut self) {
        let mut begins = vec![false; CODES];
        for &p in self.prefix.iter().filter(|&&p| p != FREE) {
            begins[usize::from(p)] = true;
        }
        for (p, _) in self
            .prefix
            .iter_mut()
            .zip(begins)
            .filter(|(_, begins)| !begins)
        {
            *p = FREE;
        }
        self.next = COMMAND + 1;
    }
    /// The bytes of a string, from its end.
    fn read(&self, mut code: usize, out: &mut Vec<u8>) -> Result<()> {
        out.clear();
        while code > COMMAND {
            // A string that was given up can begin itself.
            if self.prefix[code] == FREE || out.len() > CODES {
                return Err(corrupt());
            }
            out.push(self.last[code]);
            code = self.prefix[code].into();
        }
        out.push(code as u8);
        Ok(())
    }
}

/// Dynamic LZW with codes of 9 to 13 bits.
pub(super) fn unshrink(
    input: &mut impl BufRead,
    out: &mut impl Write,
    size: u64,
    work: &mut Work,
) -> Result<()> {
    let mut bits = Bits::new(input);
    let mut strings = Strings {
        prefix: vec![FREE; CODES],
        last: vec![0; CODES],
        next: COMMAND + 1,
    };
    let mut width = 9;
    let mut before: Option<usize> = None;
    let mut text = Vec::new();
    let mut left = size;
    let mut out = io::BufWriter::new(out);
    while left != 0 {
        let code = bits.take(width)?;
        if code == COMMAND {
            match bits.take(width)? {
                1 if width < 13 => width += 1,
                2 => strings.clear(),
                _ => return Err(corrupt()),
            }
            work.charge(CODES as u64)?;
            continue;
        }
        // The string before this one and the first byte of this one get the
        // next code, which can be the one that was read.
        let new = before.and_then(|before| Some((before, strings.free()?)));
        match new {
            Some((before, own)) if own == code => {
                strings.read(before, &mut text)?;
                strings.last[own] = *text.last().ok_or_else(corrupt)?;
                text.insert(0, strings.last[own]);
                strings.prefix[own] = before as u16;
            }
            _ => {
                strings.read(code, &mut text)?;
                if let Some((before, own)) = new {
                    strings.last[own] = *text.last().ok_or_else(corrupt)?;
                    strings.prefix[own] = before as u16;
                }
            }
        }
        before = Some(code);
        work.charge(text.len() as u64)?;
        left = left.checked_sub(text.len() as u64).ok_or_else(corrupt)?;
        text.reverse();
        out.write_all(&text)?;
    }
    out.flush()
}

/// A Shannon-Fano code of at most 16 bits. The longest codes have the lowest
/// values, and among those of one length the last symbol has.
struct Code {
    /// The lowest value of each length, and how many there are.
    lengths: [(usize, usize); 17],
    /// The symbols from the lowest value of each length on.
    symbols: [Vec<u8>; 17],
}
impl Code {
    /// The lengths stand in front of the data: bytes with a length and the
    /// number of symbols in a row that have it, both less one.
    fn read(bits: &mut Bits<impl BufRead>, count: usize) -> Result<Self> {
        let mut symbols: [Vec<u8>; 17] = Default::default();
        let mut at = 0;
        for _ in 0..=bits.take(8)? {
            let len = 1 + bits.take(4)?;
            for _ in 0..=bits.take(4)? {
                symbols[len].push(at as u8);
                at += 1;
            }
        }
        if at != count {
            return Err(corrupt());
        }
        let mut lengths = [(0, 0); 17];
        let mut value = 0;
        for len in (1..=16).rev() {
            symbols[len].reverse();
            lengths[len] = (value, symbols[len].len());
            value += symbols[len].len();
            if value > 1 << len {
                return Err(corrupt());
            }
            // The first of the codes that are one bit shorter.
            value = value.div_ceil(2);
        }
        Ok(Self { lengths, symbols })
    }
    fn symbol(&self, bits: &mut Bits<impl BufRead>) -> Result<usize> {
        let mut value = 0;
        for len in 1..=16 {
            value = value << 1 | bits.take(1)?;
            let (first, count) = self.lengths[len];
            if (first..first + count).contains(&value) {
                return Ok(self.symbols[len][value - first].into());
            }
        }
        Err(corrupt())
    }
}

/// LZ77 with Shannon-Fano codes. §4.4.4: bit 1 stands for a window of 8 KiB,
/// not 4, and bit 2 for a code for the literal bytes.
pub(super) fn explode(
    input: &mut impl BufRead,
    out: &mut impl Write,
    size: u64,
    flags: u16,
    work: &mut Work,
) -> Result<()> {
    let mut bits = Bits::new(input);
    let literals = (flags & 4 != 0)
        .then(|| Code::read(&mut bits, 256))
        .transpose()?;
    let lengths = Code::read(&mut bits, 64)?;
    let distances = Code::read(&mut bits, 64)?;
    let low = if flags & 2 != 0 { 7 } else { 6 };
    let least = if literals.is_some() { 3 } else { 2 };
    // What is copied from in front of the data is zero.
    let mut out = Window::zeros(out);
    let mut left = size;
    while left != 0 {
        if bits.take(1)? == 1 {
            let byte = match &literals {
                Some(code) => code.symbol(&mut bits)?,
                None => bits.take(8)?,
            };
            out.push(byte as u8)?;
            left -= 1;
            work.charge(1)?;
            continue;
        }
        let near = bits.take(low)?;
        let distance = (distances.symbol(&mut bits)? << low | near) + 1;
        let mut len = lengths.symbol(&mut bits)?;
        if len == 63 {
            len += bits.take(8)?;
        }
        len += least;
        left = left.checked_sub(len as u64).ok_or_else(corrupt)?;
        work.charge(len as u64)?;
        out.copy(distance, len)?;
    }
    out.finish()
}
