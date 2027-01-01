//! The coded data of a scan: T.81 annexes C, F, and G.
use super::{Block, ZIGZAG};

/// Take the data of a scan up to the next marker that is no restart: the bytes without those that
/// are stuffed behind 0xff, where each part between two restarts ends, up to MOST of them, and how
/// long it all was.
pub fn split(bytes: &[u8], most: usize) -> (Vec<u8>, Vec<usize>, usize) {
    let mut data = Vec::with_capacity(bytes.len());
    let mut ends = Vec::new();
    let mut at = 0;
    loop {
        let rest = &bytes[at..];
        let Some(count) = rest.iter().position(|byte| *byte == 0xff) else {
            data.extend_from_slice(rest);
            at = bytes.len();
            break;
        };
        data.extend_from_slice(&rest[..count]);
        at += count;
        match rest.get(count + 1) {
            Some(0) => {
                data.push(0xff);
                at += 2;
            }
            Some(0xd0..=0xd7) => {
                if ends.len() < most {
                    ends.push(data.len());
                }
                at += 2;
            }
            // Any number of these can stand ahead of a marker.
            Some(0xff) => at += 1,
            Some(_) => break,
            None => {
                at = bytes.len();
                break;
            }
        }
    }
    (data, ends, at)
}

const QUICK: u32 = 10;
/// A table of Huffman codes.
pub struct Table {
    /// For the next ten bits, the symbol and the length of its code, or 0 where that is longer.
    quick: Box<[u16; 1 << QUICK]>,
    /// For each length, the first code that is too large for it, as 16 bits, and what to add to a
    /// code to get the place of its symbol.
    ends: [u32; 17],
    shifts: [i32; 17],
    symbols: Vec<u8>,
}
impl Table {
    /// Build one as annex C says.
    pub fn new(counts: &[u8; 16], symbols: &[u8]) -> Option<Self> {
        let mut own = Self {
            quick: Box::new([0; 1 << QUICK]),
            ends: [0; 17],
            shifts: [0; 17],
            symbols: symbols.to_vec(),
        };
        let (mut code, mut at) = (0u32, 0usize);
        for (length, count) in (1u32..).zip(counts) {
            let count = u32::from(*count);
            own.shifts[length as usize] = at as i32 - code as i32;
            if code + count > 1 << length {
                return None;
            }
            if length <= QUICK {
                let room = 1usize << (QUICK - length);
                let entries = symbols[at..].iter().take(count as usize);
                for (index, symbol) in entries.enumerate() {
                    let start = (code as usize + index) * room;
                    let entry = u16::from(*symbol) | (length as u16) << 8;
                    own.quick[start..start + room].fill(entry);
                }
            }
            code += count;
            at += count as usize;
            own.ends[length as usize] = code << (16 - length);
            code <<= 1;
        }
        Some(own)
    }
}

/// The bits of one part of the data, the highest of each byte first.
pub struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    /// The next bits stand at the top.
    hold: u64,
    count: u32,
    /// How many bits were made up behind the end.
    missing: u32,
}
impl<'a> Bits<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            hold: 0,
            count: 0,
            missing: 0,
        }
    }
    /// Have at least 56 bits, or as many as are left with zeros behind them.
    #[inline(always)]
    fn fill(&mut self) {
        if let Some(next) = self
            .bytes
            .get(self.at..)
            .and_then(|rest| rest.first_chunk::<8>())
        {
            self.hold |= u64::from_be_bytes(*next) >> self.count;
            self.at += ((63 - self.count) >> 3) as usize;
            self.count |= 56;
        } else {
            self.fill_slowly();
        }
    }
    #[cold]
    fn fill_slowly(&mut self) {
        while self.count <= 56 {
            match self.bytes.get(self.at) {
                Some(byte) => {
                    self.hold |= u64::from(*byte) << (56 - self.count);
                    self.at += 1;
                }
                None => self.missing = self.missing.saturating_add(8),
            }
            self.count += 8;
        }
    }
    /// Whether something was read that is not there.
    pub fn is_over(&self) -> bool {
        self.missing > self.count
    }
    #[inline(always)]
    fn skip(&mut self, count: u32) {
        self.hold <<= count;
        self.count -= count;
    }
    /// Up to 16 bits as a number.
    #[inline(always)]
    pub fn take(&mut self, count: u32) -> u32 {
        if self.count < count {
            self.fill();
        }
        self.pull(count)
    }
    /// The same where there are enough.
    #[inline(always)]
    fn pull(&mut self, count: u32) -> u32 {
        let value = (self.hold >> 32 >> (32 - count)) as u32;
        self.skip(count);
        value
    }
    #[inline(always)]
    fn symbol(&mut self, table: &Table) -> u8 {
        let entry = table.quick[(self.hold >> (64 - QUICK)) as usize];
        if entry != 0 {
            self.skip(u32::from(entry >> 8));
            return entry as u8;
        }
        self.long_symbol(table)
    }
    fn long_symbol(&mut self, table: &Table) -> u8 {
        let next = (self.hold >> 48) as u32;
        for length in QUICK + 1..=16 {
            if next < table.ends[length as usize] {
                self.skip(length);
                let code = (next >> (16 - length)) as i32;
                let at = code + table.shifts[length as usize];
                let symbol = usize::try_from(at)
                    .ok()
                    .and_then(|at| table.symbols.get(at));
                return symbol.copied().unwrap_or(0);
            }
        }
        // No code. What follows makes no sense either, but it ends.
        self.skip(16);
        0
    }
    /// A number of COUNT bits, with its sign: Figure F.12.
    #[inline(always)]
    fn signed(&mut self, count: u32) -> i32 {
        let value = self.pull(count) as i32;
        // The numbers whose first bit is 0 are those below 0.
        let is_below = value < 1 << count >> 1;
        value.wrapping_add(if is_below { (-1 << count) + 1 } else { 0 })
    }
    /// By how much the mean of a block differs from the one before it.
    #[inline(always)]
    pub fn difference(&mut self, table: &Table) -> i32 {
        self.fill();
        let count = u32::from(self.symbol(table)).min(16);
        self.signed(count)
    }
    /// A whole block: Figures F.13 and F.14. The answer is how many of its rows have anything.
    #[inline(always)]
    pub fn block(&mut self, dc: &Table, ac: &Table, before: &mut i32, out: &mut Block) -> usize {
        *before = before.wrapping_add(self.difference(dc));
        out[0] = *before as i16;
        let mut at = 1usize;
        let mut used = 0u8;
        while at < 64 {
            // A code and what follows it have 31 bits at most.
            if self.count < 32 {
                self.fill();
            }
            let symbol = self.symbol(ac);
            let (run, count) = (usize::from(symbol >> 4), u32::from(symbol & 15));
            if count == 0 {
                if run != 15 {
                    break;
                }
                at += 16;
                continue;
            }
            at += run;
            let value = self.signed(count);
            let Some(place) = ZIGZAG.get(at) else {
                break;
            };
            out[usize::from(*place & 63)] = value as i16;
            used = used.max(*place);
            at += 1;
        }
        usize::from(used >> 3) + 1
    }
    /// The first bits of a band of coefficients: section G.1.2.2.
    pub fn first_band(
        &mut self,
        table: &Table,
        own: &mut Block,
        (first, last): (usize, usize),
        low: u8,
        run: &mut u32,
    ) {
        if *run > 0 {
            *run -= 1;
            return;
        }
        let mut at = first;
        while at <= last {
            if self.count < 32 {
                self.fill();
            }
            let symbol = self.symbol(table);
            let (zeros, count) = (usize::from(symbol >> 4), u32::from(symbol & 15));
            if count == 0 {
                if zeros < 15 {
                    *run = (1 << zeros) + self.pull(zeros as u32) - 1;
                    return;
                }
                at += 16;
                continue;
            }
            at += zeros;
            let value = self.signed(count);
            let Some(place) = ZIGZAG.get(at) else {
                return;
            };
            own[usize::from(*place)] = value.wrapping_shl(low.into()) as i16;
            at += 1;
        }
    }
    /// One more bit for each coefficient of a band: section G.1.2.3.
    pub fn next_band(
        &mut self,
        table: &Table,
        own: &mut Block,
        (first, last): (usize, usize),
        low: u8,
        run: &mut u32,
    ) {
        let step = 1i16 << low;
        // A coefficient that is there already gets the bit, away from 0.
        let refine = |bits: &mut Self, value: &mut i16| {
            if bits.take(1) != 0 && *value & step == 0 {
                *value = value.wrapping_add(if *value < 0 { -step } else { step });
            }
        };
        let mut at = first;
        if *run == 0 {
            while at <= last {
                if self.count < 32 {
                    self.fill();
                }
                let symbol = self.symbol(table);
                let (mut zeros, count) = (u32::from(symbol >> 4), symbol & 15);
                let mut new = 0;
                if count != 0 {
                    new = if self.pull(1) != 0 { step } else { -step };
                } else if zeros < 15 {
                    *run = (1 << zeros) + self.pull(zeros);
                    break;
                }
                while at <= last {
                    let value = &mut own[usize::from(ZIGZAG[at])];
                    at += 1;
                    if *value != 0 {
                        refine(self, value);
                    } else if zeros == 0 {
                        *value = new;
                        break;
                    } else {
                        zeros -= 1;
                    }
                }
                if self.is_over() {
                    return;
                }
            }
        }
        if *run > 0 {
            for place in ZIGZAG.iter().take(last + 1).skip(at) {
                let value = &mut own[usize::from(*place)];
                if *value != 0 {
                    refine(self, value);
                }
            }
            *run -= 1;
        }
    }
}
