//! Deflate64, method 9, APPNOTE §5.6. It is RFC 1951 with a window of 64 KiB,
//! two more distance codes, and a last length code that has 16 more bits.
use super::*;
use std::io::BufRead;

const WINDOW: usize = 1 << 16;
/// The bits of a code that one look into a table settles.
const FAST: usize = 10;

fn corrupt() -> io::Error {
    bad("invalid Deflate64 data")
}

/// Bits from the low end of each byte, as in RFC 1951 section 3.1.1. It takes no
/// byte before it needs one, so what follows the data stays in `input`.
pub(super) struct Bits<'a, R> {
    input: &'a mut R,
    held: u64,
    count: usize,
}
impl<'a, R: BufRead> Bits<'a, R> {
    pub fn new(input: &'a mut R) -> Self {
        Self {
            input,
            held: 0,
            count: 0,
        }
    }
    #[inline]
    fn pull(&mut self) -> Result<()> {
        let end = || bad("the compressed data end too early");
        let &b = self.input.fill_buf()?.first().ok_or_else(end)?;
        self.input.consume(1);
        self.held |= u64::from(b) << self.count;
        self.count += 8;
        Ok(())
    }
    #[inline]
    fn drop(&mut self, n: usize) {
        self.held >>= n;
        self.count -= n;
    }
    /// At most 16 bits.
    #[inline]
    pub fn take(&mut self, n: usize) -> Result<usize> {
        while self.count < n {
            self.pull()?;
        }
        let out = self.held as usize & ((1 << n) - 1);
        self.drop(n);
        Ok(out)
    }
}

/// A Huffman code, RFC 1951 section 3.2.2.
struct Code {
    /// By the next bits: the symbol and, in the low four bits, the length of its
    /// code. 0 for a longer one.
    fast: Vec<u16>,
    /// How many codes each length has.
    counts: [usize; 16],
    /// The symbols, in the order of their codes.
    symbols: Vec<u16>,
}
impl Code {
    /// `lone`: a single code of any length is fine, and so is none.
    fn new(lengths: &[u8], lone: bool) -> Result<Self> {
        let mut counts = [0; 16];
        lengths.iter().for_each(|&n| counts[usize::from(n)] += 1);
        let used = lengths.len() - counts[0];
        counts[0] = 0;
        let taken: usize = (1..16).map(|n| counts[n] << (15 - n)).sum();
        if taken > 1 << 15 || taken < 1 << 15 && !(lone && used < 2) {
            return Err(corrupt());
        }
        let mut symbols: Vec<u16> = (0..lengths.len() as u16).collect();
        symbols.retain(|&s| lengths[usize::from(s)] != 0);
        symbols.sort_by_key(|&s| lengths[usize::from(s)]);
        let mut fast = vec![0; 1 << FAST];
        let (mut code, mut last) = (0u16, 0);
        for &symbol in &symbols {
            let len = usize::from(lengths[usize::from(symbol)]);
            code <<= len - last;
            last = len;
            if len > FAST {
                break;
            }
            // The first bit of a code comes first.
            let start = usize::from(code.reverse_bits() >> (16 - len));
            for entry in fast[start..].iter_mut().step_by(1 << len) {
                *entry = symbol << 4 | len as u16;
            }
            code += 1;
        }
        Ok(Self {
            fast,
            counts,
            symbols,
        })
    }

    #[inline]
    fn read(&self, bits: &mut Bits<impl BufRead>) -> Result<usize> {
        loop {
            let entry = usize::from(self.fast[bits.held as usize & ((1 << FAST) - 1)]);
            let len = entry & 15;
            if len != 0 && len <= bits.count {
                bits.drop(len);
                return Ok(entry >> 4);
            }
            if bits.count >= FAST {
                if let Some(symbol) = self.long(bits) {
                    return Ok(symbol);
                }
                if bits.count >= 15 {
                    return Err(corrupt());
                }
            }
            bits.pull()?;
        }
    }

    /// Follow a long code bit by bit through the codes of each length.
    fn long(&self, bits: &mut Bits<impl BufRead>) -> Option<usize> {
        let (mut code, mut first, mut before) = (0, 0, 0);
        for len in 1..=bits.count.min(15) {
            code = code << 1 | (bits.held >> (len - 1)) as usize & 1;
            let count = self.counts[len];
            if code < first + count {
                bits.drop(len);
                return Some(self.symbols[before + code - first].into());
            }
            before += count;
            first = (first + count) << 1;
        }
        None
    }
}

/// The last 64 KiB, which go out as a whole.
pub(super) struct Window<W> {
    out: W,
    data: Vec<u8>,
    at: usize,
    /// It has been full before.
    full: bool,
}
impl<W: Write> Window<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            data: vec![0; WINDOW],
            at: 0,
            full: false,
        }
    }
    /// As if zeros had come first.
    pub fn zeros(out: W) -> Self {
        Self {
            full: true,
            ..Self::new(out)
        }
    }
    /// Write what is left.
    pub fn finish(mut self) -> Result<()> {
        self.out.write_all(&self.data[..self.at])
    }
    #[inline]
    pub fn push(&mut self, b: u8) -> Result<()> {
        self.data[self.at] = b;
        self.at += 1;
        if self.at == WINDOW {
            self.out.write_all(&self.data)?;
            (self.at, self.full) = (0, true);
        }
        Ok(())
    }
    pub fn copy(&mut self, distance: usize, len: usize) -> Result<()> {
        if distance > self.at && !self.full {
            return Err(corrupt());
        }
        let from = (self.at + WINDOW - distance) % WINDOW;
        if len <= distance && from + len <= WINDOW && self.at + len < WINDOW {
            // The two do not overlap where `from` is behind, because the window
            // has all of the distance.
            self.data.copy_within(from..from + len, self.at);
            self.at += len;
            return Ok(());
        }
        for _ in 0..len {
            self.push(self.data[(self.at + WINDOW - distance) % WINDOW])?;
        }
        Ok(())
    }
}

/// The two codes of a block, RFC 1951 section 3.2.7.
fn codes(bits: &mut Bits<impl BufRead>) -> Result<(Code, Code)> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let literals = 257 + bits.take(5)?;
    let all = literals + 1 + bits.take(5)?;
    let mut short = [0; 19];
    for &i in &ORDER[..4 + bits.take(4)?] {
        short[i] = bits.take(3)? as u8;
    }
    let short = Code::new(&short, false)?;
    let mut lengths = Vec::with_capacity(all);
    while lengths.len() < all {
        let (value, times) = match short.read(bits)? {
            16 => (*lengths.last().ok_or_else(corrupt)?, 3 + bits.take(2)?),
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            n => (n as u8, 1),
        };
        lengths.resize(lengths.len() + times, value);
    }
    // Without the end of the block there would be no end.
    if lengths.len() > all || lengths[256] == 0 || literals > 286 {
        return Err(corrupt());
    }
    let (literals, distances) = lengths.split_at(literals);
    Ok((Code::new(literals, true)?, Code::new(distances, true)?))
}

/// Decode the data to their end, and leave what follows them in `input`.
pub(super) fn decode(input: &mut impl BufRead, out: impl Write, work: &mut Work) -> Result<()> {
    let mut bits = Bits::new(input);
    let mut out = Window::new(out);
    loop {
        let last = bits.take(1)? == 1;
        work.charge(1)?;
        let (literals, distances) = match bits.take(2)? {
            0 => {
                bits.drop(bits.count % 8);
                let len = bits.take(16)?;
                if bits.take(16)? != !len & 0xffff {
                    return Err(corrupt());
                }
                work.charge(len as u64)?;
                // Nothing is held now.
                let mut left = len;
                while left != 0 {
                    let data = bits.input.fill_buf()?;
                    let n = left.min(data.len()).min(WINDOW - out.at);
                    let &last = data[..n].last().ok_or_else(corrupt)?;
                    out.data[out.at..][..n].copy_from_slice(&data[..n]);
                    bits.input.consume(n);
                    left -= n;
                    out.at += n - 1;
                    out.push(last)?;
                }
                if last {
                    break;
                }
                continue;
            }
            1 => {
                let mut fixed = [8; 288];
                fixed[144..256].fill(9);
                fixed[256..280].fill(7);
                (Code::new(&fixed, false)?, Code::new(&[5; 32], false)?)
            }
            2 => codes(&mut bits)?,
            _ => return Err(corrupt()),
        };
        loop {
            let len = match literals.read(&mut bits)? {
                b @ 0..256 => {
                    work.charge(1)?;
                    out.push(b as u8)?;
                    continue;
                }
                256 => break,
                n @ 257..265 => n - 254,
                n @ 265..285 => {
                    let extra = (n - 261) / 4;
                    3 + ((4 + (n - 1) % 4) << extra) + bits.take(extra)?
                }
                285 => 3 + bits.take(16)?,
                _ => return Err(corrupt()),
            };
            let distance = match distances.read(&mut bits)? {
                n @ 0..4 => 1 + n,
                n => {
                    let extra = n / 2 - 1;
                    1 + ((2 + n % 2) << extra) + bits.take(extra)?
                }
            };
            work.charge(len as u64)?;
            out.copy(distance, len)?;
        }
        if last {
            break;
        }
    }
    out.finish()
}

/// One block with the fixed codes: an `a`, 65538 more of them from `back` bytes
/// away, and the three bytes that are 65536 bytes away.
#[cfg(test)]
fn block(back: usize) -> Vec<u8> {
    let mut bits = vec![1, 1, 0];
    let code = |bits: &mut Vec<_>, n: usize, len| bits.extend((0..len).rev().map(|i| n >> i & 1));
    let extra = |bits: &mut Vec<_>, n: usize, len| bits.extend((0..len).map(|i| n >> i & 1));
    code(&mut bits, 0x30 + 97, 8);
    code(&mut bits, 0xc0 + 5, 8);
    extra(&mut bits, 0xffff, 16);
    code(&mut bits, back - 1, 5);
    code(&mut bits, 1, 7);
    code(&mut bits, 31, 5);
    extra(&mut bits, 0x3fff, 14);
    code(&mut bits, 0, 7);
    let byte = |b: &[usize]| b.iter().rev().fold(0, |n, bit| n << 1 | *bit as u8);
    bits.chunks(8).map(byte).collect()
}

#[test]
fn the_longest_match_and_the_farthest_one() {
    let work = &mut Work {
        limit: u64::MAX,
        steps: 0,
    };
    let good = block(1);
    let input = [&good[..], b"next"].concat();
    let (mut rest, mut out) = (&input[..], Vec::new());
    decode(&mut rest, &mut out, work).unwrap();
    assert!(out.len() == 65542 && out.iter().all(|&b| b == b'a'));
    assert_eq!(rest, b"next");
    // Nothing is two bytes back yet.
    assert!(decode(&mut &block(2)[..], &mut out, work).is_err());
    for n in 0..good.len() {
        assert!(decode(&mut &good[..n], &mut io::sink(), work).is_err());
    }
}
