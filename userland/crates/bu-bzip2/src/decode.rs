use super::{fourth, promote, randomized, BLOCK, END, GROUP, MAX_BITS, SYMBOLS, TABLES, UNIT};
use bu_crc::crc32_bzip2;
use bu_sys::front::{Front, Task};
use std::cell::Cell;
use std::io::{self, BufRead, BufReader, Read, Write};

#[derive(Debug)]
pub enum DecodeError {
    Io(io::Error),
    Magic,
    Truncated,
    Corrupt,
    Limit,
}
use DecodeError::*;
type Result<T> = std::result::Result<T, DecodeError>;
impl From<io::Error> for DecodeError {
    fn from(e: io::Error) -> Self {
        Io(e)
    }
}

/// Charge input octets (including table deltas), decoded symbols, BWT
/// rows, and expanded bytes. Concatenated members share the budget.
pub struct Meter {
    limit: u64,
    pub steps: u64,
}
impl Default for Meter {
    fn default() -> Self {
        Self::limited(u64::MAX)
    }
}
impl Meter {
    pub fn limited(limit: u64) -> Self {
        Self { limit, steps: 0 }
    }
    fn charge(&mut self, n: usize) -> Result<()> {
        self.steps = self.steps.saturating_add(n as u64);
        if self.steps > self.limit {
            return Err(Limit);
        }
        Ok(())
    }
}

// §2.1. Unread bits occupy the low end, oldest first. Only Huffman
// lookahead inside a block reads beyond the next byte boundary.
struct Bits<'a> {
    input: BufReader<&'a mut dyn Read>,
    bits: u64,
    left: u32,
    meter: &'a mut Meter,
}
impl Bits<'_> {
    fn peek(&mut self, n: u32) -> Result<u32> {
        while self.left < n {
            let bytes = self.input.fill_buf()?;
            self.meter.charge(1)?;
            let b = *bytes.first().ok_or(Truncated)?;
            self.bits = (self.bits << 8) | u64::from(b);
            self.left += 8;
            self.input.consume(1);
        }
        Ok(((self.bits >> (self.left - n)) & ((1u64 << n) - 1)) as u32)
    }
    fn take(&mut self, n: u32) -> Result<u32> {
        let x = self.peek(n)?;
        self.left -= n;
        Ok(x)
    }
    fn alphabet(&mut self, stack: &mut Vec<u8>) -> Result<()> {
        // §2.2.3.2.1. High bits precede low bits at both levels.
        let groups = self.take(16)?;
        stack.clear();
        for i in 0..16 {
            if groups & (0x8000 >> i) == 0 {
                continue;
            }
            let flags = self.take(16)?;
            for j in 0..16 {
                if flags & (0x8000 >> j) != 0 {
                    stack.push(i * 16 + j);
                }
            }
        }
        if stack.is_empty() {
            return Err(Corrupt);
        }
        Ok(())
    }
    fn selectors(&mut self, count: usize, selectors: &mut Vec<u8>) -> Result<()> {
        // §2.2.3.2.2. Read even unused selectors. The wire's 15 bits
        // bound storage independently of the number of decoded groups.
        let n = self.take(15)?;
        let mut order = [0, 1, 2, 3, 4, 5];
        selectors.clear();
        for _ in 0..n {
            let mut rank = 0;
            while self.take(1)? != 0 {
                rank += 1;
                if rank >= count {
                    return Err(Corrupt);
                }
            }
            selectors.push(promote(&mut order, rank));
        }
        Ok(())
    }
    fn table(&mut self, symbols: usize, table: &mut Table) -> Result<()> {
        // §2.2.3.2.3. Check each intermediate length, including the start.
        let mut length = self.take(5)? as usize;
        let mut lengths = [0; SYMBOLS];
        let mut counts = [0u32; MAX_BITS + 1];
        for item in &mut lengths[..symbols] {
            loop {
                if !(1..=MAX_BITS).contains(&length) {
                    return Err(Corrupt);
                }
                if self.take(1)? == 0 {
                    break;
                }
                if self.take(1)? == 0 {
                    length += 1
                } else {
                    length -= 1
                }
            }
            *item = length;
            counts[length] += 1;
        }
        // RFC 1951 §3.2.2. A short prefix resolves common codes in
        // one lookup. Store longer codes by length and canonical order.
        let (mut code, mut place) = (0, 0);
        for (len, &count) in counts.iter().enumerate().skip(1) {
            code <<= 1;
            (table.first[len], table.offset[len]) = (code, place);
            code += count;
            place += count as usize;
        }
        table.offset[MAX_BITS + 1] = symbols;
        let mut next = table.offset;
        for (symbol, &len) in lengths[..symbols].iter().enumerate() {
            table.order[next[len]] = symbol as u16;
            next[len] += 1;
        }
        // The short codes come first, and what they leave belongs to the longer ones. A table
        // can have too many codes. The last ones never occur then.
        let mut rest = &mut table.fast[..];
        for len in 1..=FAST {
            for symbol in &table.order[table.offset[len]..table.offset[len + 1]] {
                let size = rest.len().min(1 << (FAST - len));
                let (entries, more) = rest.split_at_mut(size);
                entries.fill(symbol << 5 | len as u16);
                rest = more;
            }
        }
        rest.fill(0);
        Ok(())
    }
    /// Read a block's symbols, and undo the move to front and the runs of its first byte
    /// (§§2.2.1.3-5). The rows of the block go to `rows`, and their number is returned, with
    /// the first row whose first byte is each byte.
    fn block<T: Row>(
        &mut self,
        limit: usize,
        rows: &mut [T],
        codes: &mut Codes,
    ) -> Result<(usize, [u32; 256])> {
        let Codes {
            stack,
            selectors,
            tables,
        } = codes;
        self.alphabet(stack)?;
        let eob = stack.len() + 1;
        let count = self.take(3)? as usize;
        if !(2..=TABLES).contains(&count) {
            return Err(Corrupt);
        }
        self.selectors(count, selectors)?;
        tables.resize_with(count, Default::default);
        for table in &mut *tables {
            self.table(eob + 1, table)?;
        }
        bu_sys::front::best(Symbols {
            bits: self,
            limit,
            rows,
            stack,
            selectors,
            tables,
        })
    }
}

/// What precedes the symbols of a block. The memory serves every block.
#[derive(Default)]
struct Codes {
    /// The bytes that occur, in order.
    stack: Vec<u8>,
    /// The table of each group.
    selectors: Vec<u8>,
    tables: Vec<Table>,
}

/// The symbols of a block, after its tables.
struct Symbols<'a, 'b, T> {
    bits: &'a mut Bits<'b>,
    limit: usize,
    rows: &'a mut [T],
    stack: &'a [u8],
    selectors: &'a [u8],
    tables: &'a [Table],
}
impl<T: Row> Task for Symbols<'_, '_, T> {
    type Output = Result<(usize, [u32; 256])>;

    #[inline(always)]
    fn run<F: Front>(self) -> Self::Output {
        let Symbols {
            bits,
            limit,
            rows,
            stack,
            selectors,
            tables,
        } = self;
        let mut last = Last {
            rows: &mut rows[..limit + SPARE],
            limit,
            len: 0,
            shift: 0,
            eob: stack.len() + 1,
            front: F::new(stack),
            seen: [0; 256],
        };
        for &index in selectors {
            let table = &tables[usize::from(index)];
            let first = last.len;
            // `more` is false when the block ends in the group. A damaged group is charged for
            // what was done before the damage.
            let (symbols, bytes, more) = match bits.input.buffer().first_chunk() {
                Some(window) => {
                    // Oldest bit on top.
                    let mut held = Held {
                        bits: bits.bits.unbounded_shl(64 - bits.left),
                        left: bits.left,
                        next: 0,
                    };
                    let (symbols, more) = last.group(table, &mut held, window);
                    // Give whole bytes back, but not those that were taken before this group:
                    // up to 16 bits may be left of them, and the group may be one short code.
                    let back = (held.left as usize / 8).min(held.next);
                    let bytes = held.next - back;
                    bits.left = held.left - 8 * back as u32;
                    bits.bits = held.bits.unbounded_shr(64 - bits.left);
                    (symbols, bytes, more)
                }
                None => {
                    let (mut symbols, mut more) = (0, Ok(true));
                    while matches!(more, Ok(true)) && symbols < GROUP {
                        symbols += 1;
                        let mut top = last.front.top();
                        more = table.read(bits).and_then(|s| last.push(&mut top, s));
                        last.front.put(top);
                    }
                    (symbols, 0, more)
                }
            };
            bits.input.consume(bytes);
            bits.meter.charge(bytes + symbols + last.len - first)?;
            if !more? {
                let (len, mut firsts, mut sum) = (last.len, last.seen, 0);
                for first in &mut firsts {
                    (*first, sum) = (sum, sum + *first);
                }
                return Ok((len, firsts));
            }
        }
        Err(Corrupt)
    }
}

/// A row of the sorted block: its last byte, and room for what `unpack` needs.
trait Row: Copy {
    /// `seen` is the number of rows above this one with the same byte.
    fn new(byte: u8, seen: u32) -> Self;
    /// How many to have for a block of up to `limit`.
    fn rows(limit: usize) -> usize {
        limit + SPARE
    }
}
impl Row for u32 {
    fn new(byte: u8, seen: u32) -> Self {
        seen << 8 | u32::from(byte)
    }
    // Those past the limit are never touched.
    fn rows(_: usize) -> usize {
        PLACES
    }
}
impl Row for u16 {
    fn new(byte: u8, _: u32) -> Self {
        byte.into()
    }
}

/// Rows past the last one of a block, so that short runs are stored without a loop.
const SPARE: usize = 4;

/// The last column of the sorted block, while it is read.
struct Last<'a, T, F> {
    rows: &'a mut [T],
    limit: usize,
    len: usize,
    /// The place of the next digit of a run (§2.2.1.4).
    shift: u32,
    eob: usize,
    front: F,
    seen: [u32; 256],
}
impl<T: Row, F: Front> Last<'_, T, F> {
    /// Take one symbol. False is the end of the block.
    #[inline(always)]
    fn push(&mut self, top: &mut F::Top, symbol: usize) -> Result<bool> {
        if symbol == self.eob {
            return Ok(false);
        }
        // §2.2.1.4. A digit of a run repeats the byte in front, which is rank 0. Which of the
        // two a symbol is cannot be predicted, so there is no branch on it.
        let digit = symbol < 2;
        let n = if digit {
            (symbol + 1) << (self.shift & 31)
        } else {
            1
        };
        self.shift = if digit { self.shift + 1 } else { 0 };
        let byte = self.front.decode(top, symbol.max(1) - 1);
        // The run before this digit fits, so shift stays below 21.
        if n > self.limit - self.len {
            return Err(Corrupt);
        }
        let seen = &mut self.seen[usize::from(byte)];
        let slots = &mut self.rows[self.len..];
        for (i, slot) in slots[..SPARE].iter_mut().enumerate() {
            *slot = T::new(byte, seen.wrapping_add(i as u32));
        }
        if n > SPARE {
            for (i, slot) in slots[..n].iter_mut().enumerate().skip(SPARE) {
                *slot = T::new(byte, seen.wrapping_add(i as u32));
            }
        }
        *seen = seen.wrapping_add(n as u32);
        self.len += n;
        Ok(true)
    }

    /// Take a whole group, whose bits are all in `window`, or what the block still has of it.
    /// Returns the number of symbols, and false at the end of the block.
    #[inline(always)]
    fn group(
        &mut self,
        table: &Table,
        held: &mut Held,
        window: &[u8; WINDOW],
    ) -> (usize, Result<bool>) {
        let mut top = self.front.top();
        for pair in 0..GROUP / 2 {
            // 56 bits are enough for two symbols.
            let word = window[held.next..][..8].try_into().unwrap();
            held.bits |= u64::from_be_bytes(word) >> (held.left & 63);
            held.next += (63 - held.left as usize) / 8;
            held.left |= 56;
            for i in 1..=2 {
                let entry = table.fast[(held.bits >> (64 - FAST)) as usize];
                let (symbol, len) = if entry != 0 {
                    (usize::from(entry >> 5), u32::from(entry & 31))
                } else {
                    match table.long(held.bits) {
                        Ok(found) => found,
                        Err(e) => return (2 * pair + i, Err(e)),
                    }
                };
                held.bits <<= len & 31;
                held.left -= len;
                match self.push(&mut top, symbol) {
                    Ok(true) => {}
                    end => return (2 * pair + i, end),
                }
            }
        }
        self.front.put(top);
        (GROUP, Ok(true))
    }
}

/// The bytes that the longest group can take, and the word that is loaded past them.
const WINDOW: usize = GROUP * MAX_BITS / 8 + 16;
struct Held {
    bits: u64,
    left: u32,
    next: usize,
}

// Local lookup width. Even the last code is followed by a 48-bit marker.
const FAST: usize = 10;
struct Table {
    // The symbol above the five bits of its length, or 0 where the code is longer.
    fast: [u16; 1 << FAST],
    first: [u32; MAX_BITS + 1],
    offset: [usize; MAX_BITS + 2],
    order: [u16; SYMBOLS],
}
impl Default for Table {
    fn default() -> Self {
        Self {
            fast: [0; 1 << FAST],
            first: [0; MAX_BITS + 1],
            offset: [0; MAX_BITS + 2],
            order: [0; SYMBOLS],
        }
    }
}
impl Table {
    /// The next symbol, where the bytes at hand may end within the group.
    fn read(&self, bits: &mut Bits) -> Result<usize> {
        let mut width = FAST as u32;
        let entry = self.fast[bits.peek(width)? as usize];
        if entry != 0 {
            bits.left -= u32::from(entry & 31);
            return Ok(usize::from(entry >> 5));
        }
        while width < MAX_BITS as u32 {
            width += 1;
            let code = u64::from(bits.peek(width)?) << (64 - width);
            if let Some(symbol) = self.find(code, width as usize) {
                bits.left -= width;
                return Ok(symbol);
            }
        }
        Err(Corrupt)
    }

    /// The symbol of a code longer than the lookup, and its length. `bits` has the code on top.
    #[cold]
    fn long(&self, bits: u64) -> Result<(usize, u32)> {
        (FAST + 1..=MAX_BITS)
            .find_map(|n| self.find(bits, n).map(|symbol| (symbol, n as u32)))
            .ok_or(Corrupt)
    }

    fn find(&self, bits: u64, len: usize) -> Option<usize> {
        let rank = ((bits >> (64 - len)) as u32).checked_sub(self.first[len])?;
        let codes = &self.order[self.offset[len]..self.offset[len + 1]];
        codes.get(rank as usize).map(|&symbol| symbol.into())
    }
}

/// The sorted last column of a block, one row each, and what is known about it.
struct Block<'a, T> {
    /// More than the block has.
    rows: &'a mut [T],
    len: usize,
    firsts: [u32; 256],
    origin: usize,
    randomized: bool,
}

/// Rows of 32 bits: the byte, and above it the count, in 20 bits, of rows with the same byte
/// above this one. An index of 20 bits is always within them.
const PLACES: usize = 1 << 20;
const _: () = assert!(9 * UNIT < PLACES);
type Rows = [u32; PLACES];
/// Marks a row where a part starts, with the number of the part.
const START: u32 = 1 << 31;
/// Walks at the same time, and the steps between two copies of what they found.
const WALKS: usize = 8;
const STEPS: usize = 1024;

/// A part of the block: from the row that it starts at to the start of another part.
struct Part {
    /// The row that START replaced.
    row: u32,
    walk: usize,
    from: usize,
    to: usize,
    next: usize,
}

/// What the walks need. The memory serves every block.
#[derive(Default)]
struct Found {
    /// What each walk found, last byte first.
    walks: [Vec<u8>; WALKS],
    parts: Vec<Part>,
    order: Vec<usize>,
    /// For the bytes on their way out.
    buffer: Vec<u8>,
}
/// The largest block that has a single walk. The rows of such a block are all in the nearest
/// cache, where one walk hardly waits.
const SHORT: usize = 4096;

fn expand(
    block: Block<u32>,
    found: &mut Found,
    out: &mut dyn Write,
    meter: &mut Meter,
) -> Result<u32> {
    // §2.2.1.2. The row of the rotation that starts one byte earlier is this one's rank among
    // the rows with its byte, after all rows with a lesser one. So the walk goes from the last
    // byte of the block to its first.
    let Block {
        rows,
        len,
        firsts,
        origin,
        randomized,
    } = block;
    let rows: &mut Rows = rows.first_chunk_mut().unwrap();
    let Found {
        walks: found,
        parts,
        order,
        buffer,
    } = found;
    let mut runs = Runs::new(randomized, out, meter, buffer);
    if len <= SHORT {
        let mut place = origin;
        let mut text = [0; SHORT];
        let text = &mut text[..len];
        let mut start = len;
        while start != 0 {
            let row = rows[place];
            start -= 1;
            text[start] = row as u8;
            place = firsts[usize::from(row as u8)].wrapping_add(row >> 8) as usize % PLACES;
            if place == origin {
                break;
            }
        }
        // The walk comes back early in a block that repeats itself, or in a damaged one, whose
        // length need not be a multiple of the part that repeats.
        text.copy_within(start.., 0);
        for i in len - start..len {
            text[i] = text[i - (len - start)];
        }
        for piece in text.chunks_mut(STEPS) {
            runs.feed(piece)?;
        }
        return runs.end();
    }

    // One walk waits for memory at nearly every step. So the block is cut into parts that start
    // at rows spread over it, wherever these lie in the text, and several walks go at once. Each
    // ends at the start of another part, which tells the order of the parts.
    let every = len.div_ceil((len / 1024).clamp(1, 512));
    let others = (0..len).step_by(every).filter(|&start| start != origin);
    parts.clear();
    for start in std::iter::once(origin).chain(others) {
        let row = std::mem::replace(&mut rows[start], START | parts.len() as u32);
        parts.push(Part {
            row,
            walk: 0,
            from: 0,
            to: 0,
            next: 0,
        });
    }
    // A walk with nothing left to do stays at the row after the last.
    let idle = (len as u32) << 8;
    rows[len] = idle;

    found.iter_mut().for_each(Vec::clear);
    let mut some = [[0u8; STEPS]; WALKS];
    let mut waiting = 0..parts.len();
    let mut now: [Option<usize>; WALKS] = std::array::from_fn(|_| waiting.next());
    let mut row = std::array::from_fn(|walk| match now[walk] {
        Some(part) => {
            parts[part].walk = walk;
            parts[part].row
        }
        None => idle,
    });
    while now.iter().any(Option::is_some) {
        let busy = now.map(|part| part.is_some());
        let mut step = 0;
        while step < STEPS {
            step = steps(rows, &firsts, &mut row, &mut some, step);
            for walk in 0..WALKS {
                if row[walk] & START == 0 {
                    continue;
                }
                let done = &mut parts[now[walk].unwrap()];
                done.next = (row[walk] & !START) as usize;
                done.to = found[walk].len() + step;
                now[walk] = waiting.next();
                row[walk] = idle;
                if let Some(part) = now[walk] {
                    parts[part].walk = walk;
                    parts[part].from = found[walk].len() + step;
                    row[walk] = parts[part].row;
                }
            }
        }
        for ((found, some), _) in found.iter_mut().zip(&some).zip(busy).filter(|x| x.1) {
            found.extend_from_slice(some);
        }
    }

    // The rows are a permutation, so the parts come back to the first one. A block that repeats
    // itself (or a damaged one) comes back early, and starts over.
    order.clear();
    order.push(0);
    loop {
        match parts[order[order.len() - 1]].next {
            0 => break,
            next => order.push(next),
        }
    }
    let mut left = len;
    let mut piece = [0; STEPS];
    for part in order.iter().rev().cycle() {
        let part = &parts[*part];
        for bytes in found[part.walk][part.from..part.to].rchunks(STEPS) {
            let n = bytes.len().min(left);
            for (to, from) in piece.iter_mut().zip(bytes.iter().rev()) {
                *to = *from;
            }
            runs.feed(&mut piece[..n])?;
            left -= n;
        }
        if left == 0 {
            break;
        }
    }
    runs.end()
}

/// Go on with all walks until one is at the start of a part, or `some` is full.
fn steps(
    rows: &Rows,
    firsts: &[u32; 256],
    walks: &mut [u32; WALKS],
    some: &mut [[u8; STEPS]; WALKS],
    mut step: usize,
) -> usize {
    let mut now = *walks;
    while step < STEPS {
        let mut all = 0;
        for (row, some) in now.iter_mut().zip(&mut *some) {
            some[step] = *row as u8;
            let place = firsts[usize::from(*row as u8)].wrapping_add(*row >> 8);
            *row = rows[place as usize % PLACES];
            all |= *row;
        }
        step += 1;
        if all & START != 0 {
            break;
        }
    }
    *walks = now;
    step
}

// bzip2 manual §2.4, -s. Store just a 20-bit permutation (900,000
// rows fit), with the upper nibbles of adjacent entries sharing a byte.
struct Packed<'a> {
    low: &'a mut [u16],
    high: Vec<u8>,
}
impl Packed<'_> {
    fn get(&self, i: usize) -> usize {
        let nibble = (self.high[i / 2] >> ((i % 2) * 4)) & 15;
        usize::from(self.low[i]) | (usize::from(nibble) << 16)
    }
    fn set(&mut self, i: usize, n: usize) {
        self.low[i] = n as u16;
        let shift = (i % 2) * 4;
        let slot = &mut self.high[i / 2];
        *slot = (*slot & !(15 << shift)) | (((n >> 16) as u8) << shift);
    }
}
fn compact(block: Block<u16>, out: &mut dyn Write, meter: &mut Meter) -> Result<u32> {
    let Block {
        rows,
        len,
        firsts: mut ends,
        origin,
        randomized,
    } = block;
    let mut links = Packed {
        low: rows,
        high: vec![0; len.div_ceil(2)],
    };
    // Write the inverse mapping in place, consuming each byte before
    // overwriting it. Reverse only the cycle containing the origin.
    for i in 0..len {
        let pos = &mut ends[links.low[i] as usize];
        links.set(i, *pos as usize);
        *pos += 1;
    }
    let mut prev = origin;
    let mut row = links.get(origin);
    while row != origin {
        let next = links.get(row);
        links.set(row, prev);
        prev = row;
        row = next;
    }
    links.set(origin, prev);
    let mut buffer = Vec::new();
    let mut runs = Runs::new(randomized, out, meter, &mut buffer);
    let mut piece = [0; STEPS];
    let mut left = len;
    while left > 0 {
        let piece = &mut piece[..left.min(STEPS)];
        for slot in &mut *piece {
            // The sorted first column is implicit in the cumulative counts.
            *slot = ends.partition_point(|&end| end as usize <= row) as u8;
            row = links.get(row);
        }
        runs.feed(piece)?;
        left -= piece.len();
    }
    runs.end()
}

/// §2.2.1.1. Four equal bytes are followed by the number of times, up to 255, that the
/// byte comes again. This writes the data of a block, and takes its CRC, from a fixed buffer.
struct Runs<'a> {
    restore: Option<randomized::Restore>,
    out: &'a mut dyn Write,
    meter: &'a mut Meter,
    buffer: &'a mut Vec<u8>,
    crc: u32,
    last: u8,
    run: usize,
}
impl<'a> Runs<'a> {
    const FULL: usize = 32768;

    fn new(
        randomized: bool,
        out: &'a mut dyn Write,
        meter: &'a mut Meter,
        buffer: &'a mut Vec<u8>,
    ) -> Self {
        buffer.clear();
        buffer.reserve(Self::FULL);
        Self {
            restore: randomized.then(randomized::Restore::default),
            out,
            meter,
            buffer,
            crc: 0,
            last: 0,
            run: 0,
        }
    }

    /// Take the next bytes of the block, at most STEPS of them.
    fn feed(&mut self, bytes: &mut [u8]) -> Result<()> {
        if let Some(restore) = &mut self.restore {
            restore.next(bytes);
        }
        let mut bytes = &*bytes;
        while let Some((&byte, rest)) = bytes.split_first() {
            if self.run == 4 {
                self.run = 0;
                self.room(usize::from(byte))?;
                self.buffer
                    .resize(self.buffer.len() + usize::from(byte), self.last);
                bytes = rest;
            } else if self.run != 0 && byte == self.last {
                self.run += 1;
                self.room(1)?;
                self.buffer.push(byte);
                bytes = rest;
            } else {
                // A run starts here, so the next count is after the first four equal bytes.
                let (n, run) = match fourth(bytes) {
                    Some(end) => (end, 4),
                    None => {
                        let last = bytes[bytes.len() - 1];
                        let run = bytes.iter().rev().take_while(|&&b| b == last).count();
                        (bytes.len(), run)
                    }
                };
                self.room(n)?;
                self.buffer.extend_from_slice(&bytes[..n]);
                (self.last, self.run) = (bytes[n - 1], run);
                bytes = &bytes[n..];
            }
        }
        Ok(())
    }

    fn room(&mut self, n: usize) -> Result<()> {
        if self.buffer.len() + n > Self::FULL {
            self.write()?;
        }
        Ok(())
    }

    fn write(&mut self) -> Result<()> {
        self.meter.charge(self.buffer.len())?;
        self.crc = crc32_bzip2(self.crc, self.buffer);
        self.out.write_all(self.buffer)?;
        self.buffer.clear();
        Ok(())
    }

    fn end(mut self) -> Result<u32> {
        if self.run == 4 {
            return Err(Corrupt);
        }
        self.write()?;
        Ok(self.crc)
    }
}

/// Decode concatenated members. Returns true for trailing non-member data.
/// The largest allocation is one 900,000-entry u32 row array.
pub fn decode(mut input: impl Read, mut out: impl Write, meter: &mut Meter) -> Result<bool> {
    large(&mut input, &mut out, meter, &mut |_, _, _| {})
}

/// Decode with 2.5 bytes per BWT row, trading speed for space.
pub fn decode_small(mut input: impl Read, mut out: impl Write, meter: &mut Meter) -> Result<bool> {
    small(&mut input, &mut out, meter, &mut |_, _, _| {})
}

/// Report the stored and computed CRC at each block and member end.
/// A missing block number denotes the member trailer (§2.2.4).
pub fn decode_observed(
    mut input: impl Read,
    mut out: impl Write,
    meter: &mut Meter,
    save: bool,
    mut report: impl FnMut(Option<u64>, u32, u32),
) -> Result<bool> {
    let decode = if save { small } else { large };
    decode(&mut input, &mut out, meter, &mut report)
}

type Report<'a> = &'a mut dyn FnMut(Option<u64>, u32, u32);

// These two are not generic, so they are compiled here, where the profile asks
// for speed, and not in the program that calls them.
fn large(input: &mut dyn Read, out: &mut dyn Write, meter: &mut Meter, r: Report) -> Result<bool> {
    let mut memory = KEPT.take().unwrap_or_default();
    let Memory { rows, codes, found } = &mut *memory;
    let unpack =
        |block: Block<_>, out: &mut dyn Write, meter: &mut _| expand(block, found, out, meter);
    let result = members(input, out, meter, (rows, codes), unpack, r);
    KEPT.set(Some(memory));
    result
}
/// What one input leaves for the next. Many small ones would spend most of their time on new
/// memory.
#[derive(Default)]
struct Memory {
    rows: Vec<u32>,
    codes: Codes,
    found: Found,
}
thread_local!(static KEPT: Cell<Option<Box<Memory>>> = const { Cell::new(None) });
fn small(input: &mut dyn Read, out: &mut dyn Write, meter: &mut Meter, r: Report) -> Result<bool> {
    let memory = (&mut Vec::new(), &mut Codes::default());
    members(input, out, meter, memory, compact, r)
}

fn members<T: Row + Default>(
    input: &mut dyn Read,
    out: &mut dyn Write,
    meter: &mut Meter,
    (rows, codes): (&mut Vec<T>, &mut Codes),
    mut unpack: impl FnMut(Block<T>, &mut dyn Write, &mut Meter) -> Result<u32>,
    report: Report,
) -> Result<bool> {
    let mut bits = Bits {
        input: BufReader::new(input),
        bits: 0,
        left: 0,
        meter,
    };
    let mut first = true;
    loop {
        if !first && bits.input.fill_buf()?.is_empty() {
            return Ok(false);
        }
        for expected in b"BZh" {
            if bits.take(8)? != u32::from(*expected) {
                return if first { Err(Magic) } else { Ok(true) };
            }
        }
        let level = bits.take(8)? as u8;
        if !(b'1'..=b'9').contains(&level) {
            return if first { Err(Magic) } else { Ok(true) };
        }
        let limit = usize::from(level - b'0') * UNIT;
        let mut combined = 0u32;
        let mut number = 0u64;
        loop {
            let marker = (u64::from(bits.take(24)?) << 24) | u64::from(bits.take(24)?);
            let crc = bits.take(32)?;
            match marker {
                END => {
                    report(None, crc, combined);
                    if crc != combined {
                        return Err(Corrupt);
                    }
                    bits.left = 0;
                    first = false;
                    break;
                }
                BLOCK => {
                    let randomized = bits.take(1)? != 0;
                    let origin = bits.take(24)? as usize;
                    if origin >= limit {
                        return Err(Corrupt);
                    }
                    if rows.len() < T::rows(limit) {
                        *rows = vec![T::default(); T::rows(limit)];
                    }
                    let (len, firsts) = bits.block(limit, rows, codes)?;
                    if origin >= len {
                        return Err(Corrupt);
                    }
                    let block = Block {
                        rows,
                        len,
                        firsts,
                        origin,
                        randomized,
                    };
                    let actual = unpack(block, out, bits.meter)?;
                    number += 1;
                    report(Some(number), crc, actual);
                    if actual != crc {
                        return Err(Corrupt);
                    }
                    combined = combined.rotate_left(1) ^ crc;
                }
                _ => return Err(Corrupt),
            }
        }
    }
}
