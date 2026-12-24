//! The bits of a stream, and the prefix codes in it (RFC 7932 sections 1.5.1
//! and 3).
use super::{broken, check};
use std::io::{ErrorKind, Read, Result};

/// The bits come from the lowest of each byte up.
pub struct Bits<R> {
    input: R,
    buffer: Vec<u8>,
    at: usize,
    end: usize,
    /// The next `count` bits. What is above them is either zero or already the
    /// bits that follow.
    held: u64,
    count: u32,
}

impl<R: Read> Bits<R> {
    pub fn new(input: R) -> Self {
        Self {
            input,
            buffer: vec![0; 1 << 15],
            at: 0,
            end: 0,
            held: 0,
            count: 0,
        }
    }
    /// Read more into the empty buffer, and tell whether there was any.
    fn read(&mut self) -> Result<bool> {
        self.at = 0;
        self.end = 0;
        loop {
            match self.input.read(&mut self.buffer) {
                Ok(n) => {
                    self.end = n;
                    return Ok(n > 0);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
    /// Hold 32 bits or more, unless the input ends before.
    #[inline(always)]
    fn fill(&mut self) -> Result<()> {
        if self.count >= 32 {
            return Ok(());
        }
        let next = self.buffer[self.at..self.end].first_chunk::<8>();
        let Some(next) = next else {
            return self.fill_slowly();
        };
        self.held |= u64::from_le_bytes(*next) << self.count;
        let bytes = (63 - self.count) / 8;
        self.at += bytes as usize;
        self.count += 8 * bytes;
        Ok(())
    }
    #[cold]
    fn fill_slowly(&mut self) -> Result<()> {
        self.held &= (1 << self.count) - 1;
        while self.count < 32 {
            if self.at == self.end && !self.read()? {
                break;
            }
            self.held |= u64::from(self.buffer[self.at]) << self.count;
            self.at += 1;
            self.count += 8;
        }
        Ok(())
    }
    /// Whether the next command may have to wait for the input.
    pub fn dry(&self) -> bool {
        self.end - self.at < 64
    }
    #[inline(always)]
    fn skip(&mut self, n: u32) -> Result<()> {
        if n > self.count {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        self.held >>= n;
        self.count -= n;
        Ok(())
    }
    /// A number of up to 24 bits.
    #[inline(always)]
    pub fn take(&mut self, n: u32) -> Result<usize> {
        self.fill()?;
        let value = self.held & ((1 << n) - 1);
        self.skip(n)?;
        Ok(value as usize)
    }
    pub fn flag(&mut self) -> Result<bool> {
        Ok(self.take(1)? == 1)
    }
    /// Go on to the next byte. The bits before it have to be zero.
    pub fn align(&mut self) -> Result<()> {
        check(self.take(self.count % 8)? == 0)
    }
    /// Read whole bytes, from the start of one on. At the end of the input there
    /// are fewer, or none.
    pub fn bytes(&mut self, out: &mut [u8]) -> Result<usize> {
        if self.count > 0 {
            let n = out.len().min(self.count as usize / 8);
            for byte in &mut out[..n] {
                *byte = self.held as u8;
                self.held >>= 8;
                self.count -= 8;
            }
            return Ok(n);
        }
        self.held = 0;
        if self.at == self.end && !self.read()? {
            return Ok(0);
        }
        let n = out.len().min(self.end - self.at);
        out[..n].copy_from_slice(&self.buffer[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
    /// The next symbol of a code.
    #[inline(always)]
    pub fn symbol(&mut self, codes: &Codes, which: usize) -> Result<usize> {
        self.fill()?;
        let start = codes.starts[which];
        let low = self.held as usize;
        let mut cell = codes.cells[start + (low & (ROOT - 1))];
        if cell.bits > ROOT_BITS {
            let more = (1 << (cell.bits - ROOT_BITS)) - 1;
            cell = codes.cells[start + usize::from(cell.value) + (low >> ROOT_BITS & more)];
        }
        self.skip(u32::from(cell.bits))?;
        Ok(usize::from(cell.value))
    }

    /// Read a prefix code over an alphabet of this size, and add it to the others.
    pub fn code(&mut self, size: usize, codes: &mut Codes) -> Result<()> {
        let skipped = self.take(2)?;
        let mut lengths = vec![0; size];
        if skipped == 1 {
            let count = self.take(2)? + 1;
            let width = usize::BITS - (size - 1).leading_zeros();
            let mut symbols = [0; 4];
            for i in 0..count {
                let own = self.take(width)?;
                check(own < size && !symbols[..i].contains(&own))?;
                symbols[i] = own;
            }
            let own: &[u8] = match count {
                1 => {
                    codes.single(symbols[0]);
                    return Ok(());
                }
                2 => &[1, 1],
                3 => &[1, 2, 2],
                _ if self.flag()? => &[1, 2, 3, 3],
                _ => &[2; 4],
            };
            for (symbol, length) in symbols.iter().zip(own) {
                lengths[*symbol] = *length;
            }
            codes.add(&lengths);
            return Ok(());
        }
        let own = self.lengths(skipped)?;
        // What is left of the space for codes of 15 bits.
        let mut space = 32768usize;
        let (mut last, mut repeated, mut previous) = (8, 0, 0);
        let mut at = 0;
        while space > 0 {
            check(at < size)?;
            let symbol = self.symbol(&own, 0)?;
            if symbol < 16 {
                lengths[at] = symbol as u8;
                at += 1;
                if symbol > 0 {
                    last = symbol as u8;
                    space = space.checked_sub(32768 >> symbol).ok_or_else(broken)?;
                }
            } else {
                // 16 repeats the last length, and 17 repeats zero. The same one
                // once more goes on with its count.
                let width = symbol as u32 - 14;
                let before = if previous == symbol { repeated } else { 0 };
                let more = self.take(width)? + 3;
                repeated = more + ((before.max(2) - 2) << width);
                let count = repeated - before;
                let part = lengths.get_mut(at..at + count).ok_or_else(broken)?;
                if symbol == 16 {
                    part.fill(last);
                    let used = count * (32768 >> last);
                    space = space.checked_sub(used).ok_or_else(broken)?;
                }
                at += count;
            }
            previous = symbol;
        }
        codes.add(&lengths);
        Ok(())
    }
    /// The code of the lengths of another one (section 3.5).
    fn lengths(&mut self, skipped: usize) -> Result<Codes> {
        const ORDER: [usize; 18] = [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let mut lengths = [0; 18];
        let mut space = 32usize;
        for symbol in &ORDER[skipped..] {
            self.fill()?;
            let (length, bits) = match self.held & 15 {
                0b0000 | 0b0100 | 0b1000 | 0b1100 => (0, 2),
                0b0010 | 0b0110 | 0b1010 | 0b1110 => (3, 2),
                0b0001 | 0b0101 | 0b1001 | 0b1101 => (4, 2),
                0b0011 | 0b1011 => (2, 3),
                0b0111 => (1, 4),
                _ => (5, 4),
            };
            self.skip(bits)?;
            lengths[*symbol] = length;
            if length > 0 {
                space = space.checked_sub(32 >> length).ok_or_else(broken)?;
                if space == 0 {
                    break;
                }
            }
        }
        let mut codes = Codes::default();
        let mut used = (0..18).filter(|i| lengths[*i] > 0);
        match (used.next(), used.next()) {
            (Some(only), None) => codes.single(only),
            _ => {
                check(space == 0)?;
                codes.add(&lengths);
            }
        }
        Ok(codes)
    }
}

const ROOT_BITS: u8 = 8;
const ROOT: usize = 1 << ROOT_BITS;
/// What some bits mean: a symbol and the length of its code. For a longer code
/// than the root has bits, the most bits that a code with this start has, and
/// where its cells are.
#[derive(Clone, Copy, Default)]
struct Cell {
    value: u16,
    bits: u8,
}
/// Prefix codes, each with its cells one after the other.
#[derive(Default)]
pub struct Codes {
    cells: Vec<Cell>,
    starts: Vec<usize>,
}
impl Codes {
    /// A code with one symbol, which takes no bits.
    fn single(&mut self, symbol: usize) {
        self.starts.push(self.cells.len());
        let value = symbol as u16;
        self.cells.extend([Cell { value, bits: 0 }; ROOT]);
    }
    /// A code whose lengths, of up to 15 bits, fill all of its space.
    fn add(&mut self, lengths: &[u8]) {
        let start = self.cells.len();
        self.starts.push(start);
        self.cells.extend([Cell::default(); ROOT]);
        // The first code of each length (section 3.2).
        let mut counts = [0; 16];
        for length in lengths {
            counts[usize::from(*length)] += 1;
        }
        let mut next = [0; 17];
        for bits in 1..16 {
            let before = if bits == 1 { 0 } else { counts[bits - 1] };
            next[bits] = (next[bits - 1] + before) << 1;
        }
        // Codes start with their highest bit, which the input has as the lowest.
        let mut own = Vec::with_capacity(lengths.len());
        for (symbol, length) in lengths.iter().enumerate().filter(|(_, n)| **n > 0) {
            let code = next[usize::from(*length)];
            next[usize::from(*length)] += 1;
            let code = (code as u16).reverse_bits() >> (16 - length);
            own.push((symbol as u16, usize::from(code), *length));
        }
        let long = own.iter().filter(|(_, _, bits)| *bits > ROOT_BITS);
        for (_, code, bits) in long.clone() {
            let root = &mut self.cells[start + (code & (ROOT - 1))];
            root.bits = root.bits.max(*bits);
        }
        for (_, code, _) in long {
            let at = start + (code & (ROOT - 1));
            // No other cell of the root starts at zero.
            if self.cells[at].value == 0 {
                self.cells[at].value = (self.cells.len() - start) as u16;
                let size = 1 << (self.cells[at].bits - ROOT_BITS);
                self.cells.resize(self.cells.len() + size, Cell::default());
            }
        }
        for (value, code, bits) in own {
            let cell = Cell { value, bits };
            if bits <= ROOT_BITS {
                for i in (code..ROOT).step_by(1 << bits) {
                    self.cells[start + i] = cell;
                }
            } else {
                let root = self.cells[start + (code & (ROOT - 1))];
                let size = 1 << (root.bits - ROOT_BITS);
                for i in (code >> ROOT_BITS..size).step_by(1 << (bits - ROOT_BITS)) {
                    self.cells[start + usize::from(root.value) + i] = cell;
                }
            }
        }
    }
}
