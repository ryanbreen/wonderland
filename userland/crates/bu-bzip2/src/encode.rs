use super::{fourth, promote, sort, BLOCK, END, GROUP, MAX_BITS, SYMBOLS, TABLES, UNIT};
use bu_crc::crc32_bzip2;
use std::io::{self, Read, Write};

/// Per-block diagnostics, reported without retaining earlier blocks.
pub struct BlockStats {
    pub crc: u32,
    pub combined: u32,
    pub size: usize,
    pub symbols: usize,
    pub alphabet: usize,
    pub tables: usize,
    pub origin: usize,
}

/// §2.2.1.1. Four bytes and a count of up to 251 more, as every bzip2 writes them.
const LONGEST: usize = 255;

// §2.1. Append fields of up to 48 bits. Whole words of 32 bits go to `ready`, and from there to
// `out` after each block.
struct Bits<W: Write> {
    out: W,
    ready: Vec<u8>,
    value: u64,
    pending: usize,
    sorter: sort::Sorter,
}
impl<W: Write> Bits<W> {
    fn push(&mut self, width: usize, value: u64) {
        if width > 32 {
            self.push(width - 32, value >> 32);
            return self.push(32, value & 0xffff_ffff);
        }
        self.value = (self.value << width) | value;
        self.pending += width;
        if self.pending >= 32 {
            self.pending -= 32;
            let word = (self.value >> self.pending) as u32;
            self.ready.extend_from_slice(&word.to_be_bytes());
        }
    }
    fn write(&mut self) -> io::Result<()> {
        self.out.write_all(&self.ready)?;
        self.ready.clear();
        Ok(())
    }
    /// End the stream with zeros up to a whole byte.
    fn finish(mut self) -> io::Result<()> {
        self.push((8 - self.pending % 8) % 8, 0);
        while self.pending > 0 {
            self.pending -= 8;
            self.ready.push((self.value >> self.pending) as u8);
        }
        self.write()?;
        self.out.flush()
    }
    fn alphabet(&mut self, used: &[bool; 256]) -> Vec<u8> {
        // §2.2.3.2.1. Build the initial MTF dictionary in byte order.
        let mask = |flags: &[bool]| {
            flags
                .iter()
                .fold(0, |mask, &flag| mask << 1 | u64::from(flag))
        };
        let rows = used.as_chunks::<16>().0;
        self.push(
            16,
            mask(&std::array::from_fn::<_, 16, _>(|i| {
                rows[i].contains(&true)
            })),
        );
        for row in rows.iter().filter(|row| row.contains(&true)) {
            self.push(16, mask(row));
        }
        (0..=255).filter(|&byte| used[usize::from(byte)]).collect()
    }
    fn block(&mut self, block: &[u8], crc: u32, combined: u32) -> io::Result<BlockStats> {
        let (origin, used) = self.sorter.transform(block);
        self.push(48, BLOCK);
        self.push(32, crc.into());
        self.push(1, 0); // §2.2.3.1: never randomize.
        self.push(24, origin as u64);
        let stack = self.alphabet(&used);
        let symbols = transform(&self.sorter.last, &stack);
        let alphabet = stack.len() + 2;
        let (lengths, selectors) = tables(&symbols, alphabet);

        // §2.2.3.2.2. MTF positions encoded as unary, terminated by 0.
        self.push(3, lengths.len() as u64);
        self.push(15, selectors.len() as u64);
        let mut order = [0, 1, 2, 3, 4, 5];
        for &index in &selectors {
            let rank = order.iter().position(|&v| v == index).unwrap();
            promote(&mut order, rank);
            self.push(rank + 1, (1 << (rank + 1)) - 2);
        }
        // §2.2.3.2.3 and RFC 1951 §3.2.2. Emit the length deltas
        // and assign codes in increasing length, then symbol order.
        let mut codes = Vec::new();
        for table in &lengths {
            let mut len = table[0];
            self.push(5, len.into());
            for &width in &table[..alphabet] {
                while len < width {
                    self.push(2, 2);
                    len += 1;
                }
                while len > width {
                    self.push(2, 3);
                    len -= 1;
                }
                self.push(1, 0);
            }
            let mut code = 0;
            let mut map = [0u32; SYMBOLS];
            for width in 1..=MAX_BITS as u8 {
                code *= 2;
                for (sym, &n) in table[..alphabet].iter().enumerate() {
                    if n == width {
                        map[sym] = code;
                        code += 1;
                    }
                }
            }
            codes.push(map);
        }
        let codes: Vec<[(u32, u8); SYMBOLS]> = std::iter::zip(&codes, &lengths)
            .map(|(codes, lengths)| std::array::from_fn(|i| (codes[i], lengths[i])))
            .collect();
        self.ready.reserve(symbols.len() * 2);
        for (group, selector) in symbols.chunks(GROUP).zip(selectors) {
            let codes = &codes[selector as usize];
            for &symbol in group {
                let (code, len) = codes[symbol as usize];
                self.push(len.into(), code.into());
            }
        }
        self.write()?;
        Ok(BlockStats {
            crc,
            combined,
            size: block.len(),
            symbols: symbols.len(),
            alphabet: stack.len(),
            tables: lengths.len(),
            origin,
        })
    }
}

// §§2.2.1.3–5. The low bits of (zeros + 1), below its leading one,
// are RUNA and RUNB in transmission order.
fn transform(last: &[u8], stack: &[u8]) -> Vec<u16> {
    let mut list = super::mtf::Dictionary::new(stack);
    let mut result = Vec::with_capacity(last.len() + 1);
    let mut zeros = 1;
    let mut front = stack[0];
    for &byte in last {
        if byte == front {
            zeros += 1;
            continue;
        }
        while zeros > 1 {
            result.push((zeros & 1) as u16);
            zeros >>= 1;
        }
        zeros = 1;
        front = byte;
        result.push(list.encode(byte) as u16 + 1);
    }
    while zeros > 1 {
        result.push((zeros & 1) as u16);
        zeros >>= 1;
    }
    result.push(stack.len() as u16 + 1);
    result
}

type Lengths = [u8; SYMBOLS];

// Huffman (1952), merging the two least weights: the leaves wait in one line, by weight and then
// by symbol, and the merged nodes in another, which grows in order by itself. Flatten frequencies
// until the longest path fits §2.2.1.5. Assign codes to absent symbols too.
fn huffman(freq: &[u32]) -> Lengths {
    let n = freq.len();
    // The weight above the number of the node.
    let mut nodes = [0u64; 2 * SYMBOLS];
    for (symbol, (node, &weight)) in nodes.iter_mut().zip(freq).enumerate() {
        *node = u64::from(weight.max(1)) << 16 | symbol as u64;
    }
    loop {
        nodes[..n].sort_unstable();
        let mut parents = [0; 2 * SYMBOLS];
        let (mut leaf, mut merged) = (0, n);
        for node in n..2 * n - 1 {
            let mut weight = 0;
            for _ in 0..2 {
                let from = if merged == node || leaf < n && nodes[leaf] < nodes[merged] {
                    &mut leaf
                } else {
                    &mut merged
                };
                parents[*from] = node;
                weight += nodes[*from] >> 16;
                *from += 1;
            }
            nodes[node] = weight << 16 | node as u64;
        }
        let mut depths = [0u8; 2 * SYMBOLS];
        for i in (0..2 * n - 2).rev() {
            depths[i] = depths[parents[i]] + 1;
        }
        // The least weight is the deepest.
        if usize::from(depths[0]) <= MAX_BITS {
            let mut result = [0; SYMBOLS];
            for (node, &depth) in nodes[..n].iter().zip(&depths) {
                result[(node & 0xffff) as usize] = depth;
            }
            return result;
        }
        for node in &mut nodes[..n] {
            let weight = *node >> 16;
            *node = (1 + weight / 2) << 16 | *node & 0xffff;
        }
    }
}

/// Sixteen times the logarithm to base 2, rounded down, by squaring.
fn log(x: u32) -> u32 {
    let whole = x.ilog2();
    let mut rest = u64::from(x) << (31 - whole);
    let mut log = whole;
    for _ in 0..4 {
        rest = (rest * rest) >> 31;
        let more = (rest >> 32) as u32;
        rest >>= more;
        log = log << 1 | more;
    }
    log
}

/// What a symbol costs with each table, in sixteenths of a bit.
type Costs = [[u16; 8]; SYMBOLS];
const BIT: u16 = 16;
const ROUNDS: usize = 5;
/// The first rounds count what a symbol's frequency is worth, and not whole bits, unless there
/// are so few symbols that the rounding of their codes matters more.
const FINE: usize = 3;
const FEW: usize = 40;

/// Blocks with fewer symbols than this try every number of tables that might pay for itself, and
/// those with fewer than twice as many try the two largest.
const BRIEF: usize = 30_000;

fn tables(symbols: &[u16], alphabet: usize) -> (Vec<Lengths>, Vec<u8>) {
    let most = (symbols.len() / 800 + 2).min(TABLES);
    let least = match symbols.len() / BRIEF {
        0 => 2,
        1 => most - 1,
        _ => return cluster(symbols, alphabet, most),
    };
    let tries = (least..=most).map(|count| cluster(symbols, alphabet, count));
    tries
        .min_by_key(|(lengths, selectors)| bits(symbols, alphabet, lengths, selectors))
        .unwrap()
}

/// The bits that a block takes for its tables, selectors, and symbols.
fn bits(symbols: &[u16], alphabet: usize, lengths: &[Lengths], selectors: &[u8]) -> usize {
    let mut total = 0;
    for table in lengths {
        let steps: usize = table[..alphabet]
            .windows(2)
            .map(|w| w[0].abs_diff(w[1]) as usize)
            .sum();
        total += 5 + alphabet + 2 * steps;
    }
    let mut order = [0, 1, 2, 3, 4, 5];
    for (group, &selector) in symbols.chunks(GROUP).zip(selectors) {
        let rank = order.iter().position(|&table| table == selector).unwrap();
        promote(&mut order, rank);
        let table = &lengths[usize::from(selector)];
        total += rank
            + 1
            + group
                .iter()
                .map(|&s| usize::from(table[usize::from(s)]))
                .sum::<usize>();
    }
    total
}

// Encoder policy (not wire constants): give each table an equal part of the groups to start
// with, in the order of how much information a group holds. Then give each group to the table
// that costs least, with its selector, and make the tables again from the groups they have.
// Ties favour smaller selectors.
fn cluster(symbols: &[u16], alphabet: usize, count: usize) -> (Vec<Lengths>, Vec<u8>) {
    let mut histogram = [0u32; SYMBOLS];
    for &symbol in symbols {
        histogram[usize::from(symbol)] += 1;
    }
    let all = log(2 * symbols.len() as u32);
    let worth = histogram.map(|n| all - log(2 * n.max(1)));
    let mut order: Vec<u64> = Vec::with_capacity(symbols.len().div_ceil(GROUP));
    for (i, group) in symbols.chunks(GROUP).enumerate() {
        let sum: u32 = group.iter().map(|&symbol| worth[usize::from(symbol)]).sum();
        order.push(u64::from(sum) * GROUP as u64 / group.len() as u64 * 65536 + i as u64);
    }
    order.sort_unstable();
    let mut selectors = vec![0; order.len()];
    let part = order.len().div_ceil(count);
    for (table, groups) in order.chunks(part).enumerate() {
        for group in groups {
            selectors[(group & 0xffff) as usize] = table as u8;
        }
    }
    let mut counts = [[0u32; SYMBOLS]; TABLES];
    for (group, &selector) in symbols.chunks(GROUP).zip(&selectors) {
        for &symbol in group {
            counts[usize::from(selector)][usize::from(symbol)] += 1;
        }
    }

    let mut costs: Costs = [[0; 8]; SYMBOLS];
    for round in 0..ROUNDS {
        for (table, counts) in counts[..count].iter().enumerate() {
            if round < FINE && alphabet >= FEW {
                let all = log(2 * counts.iter().sum::<u32>() + 2);
                for (cost, &n) in costs.iter_mut().zip(counts) {
                    cost[table] = (all - log(2 * n + 1)).clamp(2, 17 * 16) as u16;
                }
            } else {
                for (cost, len) in costs.iter_mut().zip(huffman(&counts[..alphabet])) {
                    cost[table] = u16::from(len) * BIT;
                }
            }
        }
        counts = [[0; SYMBOLS]; TABLES];
        let mut changed = false;
        // The rank of each table among the selectors (§2.2.3.2.2).
        let mut ranks: [u8; TABLES] = [0, 1, 2, 3, 4, 5];
        for (group, selector) in symbols.chunks(GROUP).zip(&mut selectors) {
            // No sum is above 50 times 20 bits.
            let mut sums = [0u16; 8];
            for &symbol in group {
                for (sum, cost) in sums.iter_mut().zip(&costs[usize::from(symbol)]) {
                    *sum = sum.wrapping_add(*cost);
                }
            }
            let mut best = (u16::MAX, 0);
            for (table, (sum, rank)) in sums.iter().zip(ranks).enumerate().take(count) {
                best = best.min((
                    sum + (u16::from(rank) + 1) * BIT * u16::from(round > 0),
                    table,
                ));
            }
            let table = best.1;
            let rank = ranks[table];
            for other in &mut ranks {
                *other += u8::from(*other < rank);
            }
            ranks[table] = 0;
            changed |= usize::from(*selector) != table;
            *selector = table as u8;
            for &symbol in group {
                counts[table][usize::from(symbol)] += 1;
            }
        }
        if !changed && round >= FINE {
            break;
        }
    }
    let lengths = counts[..count]
        .iter()
        .map(|counts| huffman(&counts[..alphabet]));
    (lengths.collect(), selectors)
}

struct Block<'a> {
    report: &'a mut dyn FnMut(BlockStats),
    data: Vec<u8>,
    limit: usize,
    crc: u32,
    combined: u32,
    /// The run that the input so far ends with, which is not in `data` yet.
    byte: u8,
    run: usize,
}
impl Block<'_> {
    fn emit(&mut self, bits: &mut Bits<impl Write>) -> io::Result<()> {
        if !self.data.is_empty() {
            self.combined = self.combined.rotate_left(1) ^ self.crc;
            (self.report)(bits.block(&self.data, self.crc, self.combined)?);
            self.crc = 0;
            self.data.clear();
        }
        Ok(())
    }

    /// Whether the block has room for a run. §2.2.1.1. A run is never cut, so that the count
    /// byte is in the same block as the four repetitions before it.
    fn fits(&self, run: usize) -> bool {
        self.data.len() + if run >= 4 { 5 } else { run } <= self.limit
    }

    fn put(&mut self, byte: u8, run: usize) {
        self.data.resize(self.data.len() + run.min(4), byte);
        if run >= 4 {
            self.data.push((run - 4) as u8);
        }
    }

    /// Put the run from earlier input in the block.
    fn settle(&mut self, bits: &mut Bits<impl Write>) -> io::Result<()> {
        if !self.fits(self.run) {
            self.emit(bits)?;
        }
        self.crc = crc32_bzip2(self.crc, &[self.byte; LONGEST][..self.run]);
        self.put(self.byte, self.run);
        self.run = 0;
        Ok(())
    }

    fn take(&mut self, bits: &mut Bits<impl Write>, mut input: &[u8]) -> io::Result<()> {
        if self.run != 0 {
            let most = &input[..input.len().min(LONGEST - self.run)];
            let more = most.iter().take_while(|&&byte| byte == self.byte).count();
            self.run += more;
            input = &input[more..];
            if input.is_empty() {
                return Ok(());
            }
            self.settle(bits)?;
        }
        // From here on each run starts in this input, so the bytes of a block are together. The
        // CRC takes them when the block ends, or the input.
        let (mut counted, mut at) = (0, 0);
        loop {
            // Everything before four equal bytes is copied as it is.
            let rest = &input[at..];
            let mut plain = match fourth(rest) {
                Some(end) => end - 4,
                None => rest.len() - ending(rest),
            };
            let room = self.limit - self.data.len();
            if plain > room {
                plain = room + 1 - ending(&rest[..room + 1]);
            }
            self.data.extend_from_slice(&rest[..plain]);
            at += plain;

            let rest = &input[at..];
            let Some(&byte) = rest.first() else { break };
            let most = &rest[..rest.len().min(LONGEST)];
            let run = most.iter().take_while(|&&other| other == byte).count();
            if run == rest.len() {
                (self.byte, self.run) = (byte, run);
                break;
            }
            if !self.fits(run) {
                self.crc = crc32_bzip2(self.crc, &input[counted..at]);
                counted = at;
                self.emit(bits)?;
            }
            self.put(byte, run);
            at += run;
        }
        self.crc = crc32_bzip2(self.crc, &input[counted..at]);
        Ok(())
    }
}

/// The number of equal bytes at the end.
fn ending(bytes: &[u8]) -> usize {
    let same = |&&byte: &&u8| Some(&byte) == bytes.last();
    bytes.iter().rev().take_while(same).count()
}

/// Write a single deterministic member at block level 1 through 9.
pub fn encode(input: impl Read, out: impl Write, level: u8) -> io::Result<()> {
    encode_observed(input, out, level, |_| {})
}

/// Encode one member, reporting each completed block in stream order.
pub fn encode_observed(
    mut input: impl Read,
    out: impl Write,
    level: u8,
    mut report: impl FnMut(BlockStats),
) -> io::Result<()> {
    if !(1..=9).contains(&level) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid bzip2 level",
        ));
    }
    let limit = UNIT * usize::from(level);
    let mut bits = Bits {
        out,
        ready: Vec::new(),
        value: 0,
        pending: 0,
        sorter: Default::default(),
    };
    bits.push(
        32,
        u32::from_be_bytes([b'B', b'Z', b'h', b'0' + level]).into(),
    );
    let mut block = Block {
        report: &mut report,
        data: Vec::with_capacity(limit),
        limit,
        crc: 0,
        combined: 0,
        byte: 0,
        run: 0,
    };
    let mut buffer = [0u8; 32768];
    loop {
        match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(size) => block.take(&mut bits, &buffer[..size])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
    }
    if block.run != 0 {
        block.settle(&mut bits)?;
    }
    block.emit(&mut bits)?;
    bits.push(48, END);
    bits.push(32, block.combined.into());
    bits.finish()
}
