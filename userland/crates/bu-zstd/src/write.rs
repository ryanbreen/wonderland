//! Write one compressed block, RFC 8878 sections 3.1.1.3, 4.1, and 4.2.
use super::*;
use crate::{
    entropy::Tree,
    matcher::{Sequence, Sequences},
};
use std::sync::LazyLock;

/// Bits in the order that the reverse reader expects: the last written are the
/// first read. `flush` stores a whole word, so eight bytes must follow.
struct Bits<'a> {
    data: &'a mut [u8],
    at: usize,
    hold: u64,
    held: u32,
}
impl<'a> Bits<'a> {
    fn new(data: &'a mut [u8]) -> Self {
        Self {
            data,
            at: 0,
            hold: 0,
            held: 0,
        }
    }
    /// Add bits to those held, up to 64 in all. `v` has no more than `n`.
    #[inline(always)]
    fn put(&mut self, v: u32, n: u32) {
        self.hold |= u64::from(v).wrapping_shl(self.held);
        self.held = self.held.wrapping_add(n);
    }
    /// Keep at most 7 bits. No more than 63 may be held.
    #[inline(always)]
    fn flush(&mut self) {
        *self.data[self.at..].first_chunk_mut().unwrap() = self.hold.to_le_bytes();
        self.at = self.at.wrapping_add((self.held / 8) as usize);
        self.hold = self.hold.wrapping_shr(self.held & 56);
        self.held &= 7;
    }
    /// The bits that follow the codes of a sequence.
    #[inline(always)]
    fn extra(&mut self, s: &Sequence, [run, offset, len, _]: [u8; 4]) {
        let mask = |v: u32, n: u32| v & !(u32::MAX.wrapping_shl(n));
        let runs = u32::from(EXTRA_LL[usize::from(run) & 63]);
        // From code 32 on, the lengths start 3 above a multiple of 2^n.
        let lens = u32::from(EXTRA_ML[usize::from(len) & 63]);
        // 7 bits and three states of 9 can be held already, and nearly always the rest fits too.
        let much = runs.wrapping_add(lens).wrapping_add(offset.into()) > 29;
        if much {
            self.flush();
        }
        self.put(mask(s.run, runs), runs);
        self.put(mask(s.len.wrapping_sub(3), lens), lens);
        if much {
            self.flush();
        }
        self.put(mask(s.offset, offset.into()), offset.into());
        self.flush();
    }
    /// The number of bytes, with zeros after the last bit.
    fn finish(mut self) -> usize {
        self.flush();
        self.at + usize::from(self.held != 0)
    }
    /// End a stream that is read backwards with its marker bit.
    fn close(mut self) -> usize {
        self.flush();
        self.put(1, 1);
        self.finish()
    }
}

/// Logarithms of shares of a table, in 256ths of a bit.
pub(super) static LOG2: LazyLock<[u16; 513]> = LazyLock::new(|| {
    std::array::from_fn(|n| match n {
        0 => 0,
        _ => ((n as f64).log2() * 256.0).round() as u16,
    })
});

/// The codes of literal lengths, offsets, or match lengths, or the weights of
/// a tree, as a table that gives the state before each symbol.
///
/// The states are those of `Table`, plus the size of the table. A symbol that
/// has `count` of the cells leads, with n bits, to the states from `count` to
/// 2 * `count` times 2^n. So the state after a symbol tells n, and its upper
/// part tells which cell the state before it is.
#[derive(Clone)]
struct Coding {
    log: u32,
    /// For each symbol, (n << 16) - (count << n) for its largest n. Adding the
    /// state leaves n, or n - 1 below the first state that needs all n bits,
    /// in the upper half.
    width: [u32; 64],
    /// Where the cells of each symbol start in `cells`, less their count.
    start: [i16; 64],
    cells: [u16; 512],
    /// The state of each symbol that is followed by the most bits. A list of
    /// weights ends where those bits are missing, so there must be some.
    first: [u16; 64],
    /// The cost of each symbol in 256ths of a bit, or none.
    price: [u16; 64],
}
const NEVER: u16 = u16::MAX;
impl Coding {
    fn new(counts: &[i32], log: usize) -> Self {
        Self::of(&Table::build(counts, log))
    }
    /// The reverse of a table.
    fn of(table: &Table) -> Self {
        let log = table.log;
        let mut counts = [0u32; 64];
        for cell in table.cells() {
            counts[usize::from(cell.symbol)] += 1;
        }
        let mut c = Self {
            log: log as u32,
            width: [0; 64],
            start: [0; 64],
            cells: [0; 512],
            first: [0; 64],
            price: [NEVER; 64],
        };
        let mut next = [0u16; 64];
        let mut sum = 0;
        for (symbol, &count) in counts.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let n = c.log - count.ilog2();
            c.width[symbol] = (n << 16).wrapping_sub(count << n);
            c.start[symbol] = sum - count as i16;
            c.price[symbol] = (256 * log) as u16 - LOG2[count as usize];
            next[symbol] = sum as u16;
            sum += count as i16;
        }
        let first = next;
        for (i, cell) in table.cells().iter().enumerate() {
            let at = &mut next[usize::from(cell.symbol)];
            c.cells[usize::from(*at)] = (i + table.cells().len()) as u16;
            *at += 1;
        }
        for (first, start) in c.first.iter_mut().zip(first) {
            *first = c.cells[usize::from(start) & 511];
        }
        c
    }
    /// A table for a single symbol, which takes no bits.
    fn single(symbol: usize) -> Self {
        let mut counts = [0; 64];
        counts[symbol] = 1;
        Self::new(&counts, 0)
    }
    /// The state to end on for a symbol with no successor.
    fn last(&self, symbol: u8) -> u32 {
        self.first[usize::from(symbol)].into()
    }
    /// The state before `state` that yields `symbol`. Writes the bits that
    /// select `state`.
    #[inline(always)]
    fn step(&self, symbol: u8, state: u32, bits: &mut Bits) -> u32 {
        let symbol = usize::from(symbol) & 63;
        let n = state.wrapping_add(self.width[symbol]) >> 16;
        bits.put(state & !(u32::MAX.wrapping_shl(n)), n);
        let rank = state.wrapping_shr(n) as i16;
        let at = self.start[symbol].wrapping_add(rank);
        self.cells[at as usize & 511].into()
    }
    /// The size of symbols with these counts, in 256ths of a bit.
    fn cost(&self, counts: &[u32]) -> Option<u64> {
        let mut sum = 0;
        for (&n, &price) in counts.iter().zip(&self.price).filter(|(&n, _)| n != 0) {
            if price == NEVER {
                return None;
            }
            sum += u64::from(n) * u64::from(price);
        }
        Some(sum)
    }
}

/// Scale counts to a power of two, keeping every symbol that occurs.
fn normalize(counts: &[u32], log: usize) -> Vec<i32> {
    let total: u64 = counts.iter().map(|&n| u64::from(n)).sum();
    let size = 1u64 << log;
    let scale = |&c: &u32| match c {
        0 => 0,
        _ => ((u64::from(c) * size + total / 2) / total).max(1) as i32,
    };
    let mut out: Vec<i32> = counts.iter().map(scale).collect();
    loop {
        let excess = out.iter().map(|&n| i64::from(n)).sum::<i64>() - size as i64;
        if excess == 0 {
            return out;
        }
        // Take from, or give to, the most common symbol: it changes least.
        let top = (0..out.len()).max_by_key(|&i| out[i]).unwrap_or(0);
        if excess < 0 {
            out[top] -= excess as i32;
        } else {
            let room = i64::from((out[top] / 4).max(1));
            out[top] -= excess.min(room) as i32;
        }
    }
}

/// Section 4.1.1, the reverse of `Table::parse`.
fn describe(counts: &[i32], log: usize) -> Vec<u8> {
    let mut data = [0; 512];
    let mut bits = Bits::new(&mut data);
    let mut put = |v: usize, n: usize| {
        bits.put(v as u32, n as u32);
        bits.flush();
    };
    put(log - 5, 4);
    let mut remaining = 1usize << log;
    let mut i = 0;
    while remaining != 0 {
        let n = (remaining + 1).ilog2() as usize;
        let cut = (2 << n) - (remaining + 2);
        let v = (counts[i] + 1) as usize;
        if v < cut {
            put(v, n);
        } else if v < 1 << n {
            put(v, n);
            put(0, 1);
        } else {
            put(v + cut - (1 << n), n);
            put(1, 1);
        }
        remaining -= counts[i].unsigned_abs() as usize;
        i += 1;
        if v == 1 {
            let mut run = counts[i..].iter().take_while(|&&c| c == 0).count();
            i += run;
            while run >= 3 {
                put(3, 2);
                run -= 3;
            }
            put(run, 2);
        }
    }
    let n = bits.finish();
    data[..n].to_vec()
}

/// How a block names the table for one kind of code.
struct Choice {
    mode: u8,
    header: Vec<u8>,
    /// None keeps the table of the block before.
    coding: Option<Box<Coding>>,
}

/// Choose the cheapest table for one kind of code. `total` is not zero.
fn choose(kind: usize, counts: &[u32; 64], total: u32, old: Option<&Coding>) -> Choice {
    static STANDARD: LazyLock<[Box<Coding>; 3]> = LazyLock::new(|| {
        std::array::from_fn(|kind| {
            let (counts, log) = Table::standard(kind);
            Box::new(Coding::new(counts, log))
        })
    });
    let standard = &STANDARD[kind];
    let used = counts.iter().rposition(|&n| n != 0).map_or(0, |i| i + 1);
    let counts = &counts[..used];
    let distinct = counts.iter().filter(|&&n| n != 0).count();
    let known = standard.cost(counts);
    if distinct == 1 && (total > 2 || known.is_none()) {
        return Choice {
            mode: 1,
            header: vec![used as u8 - 1],
            coding: Some(Box::new(Coding::single(used - 1))),
        };
    }
    let mut price = known.unwrap_or(u64::MAX);
    let mut choice = Choice {
        mode: 0,
        header: Vec::new(),
        coding: None,
    };
    if let Some(cost) = old.and_then(|c| c.cost(counts)).filter(|&c| c < price) {
        price = cost;
        choice.mode = 3;
    }
    // A table of its own costs a few bytes at least.
    if distinct > 1 && price > 256 * 24 {
        let most = if kind == 1 { 8 } else { 9 };
        let least = (distinct.next_power_of_two().ilog2() as usize).max(5);
        let log = (total.ilog2() as usize).clamp(least, most.max(least));
        let fitted = normalize(counts, log);
        // What the table will cost follows from the counts, and most small blocks need no new one.
        let each = |(&n, &share): (&u32, &i32)| {
            u64::from(n) * u64::from((256 * log) as u16 - LOG2[share as usize])
        };
        let cost: u64 = std::iter::zip(counts, &fitted).filter(|(&n, _)| n != 0).map(each).sum();
        if cost < price {
            let header = describe(&fitted, log);
            if cost + 256 * 8 * (header.len() as u64) < price {
                return Choice {
                    mode: 2,
                    header,
                    coding: Some(Box::new(Coding::new(&fitted, log))),
                };
            }
        }
    }
    if choice.mode == 0 {
        choice.coding = Some(standard.clone());
    }
    choice
}

/// The code of a literal length: section 3.1.1.3.2.1.1.
#[inline(always)]
pub(super) fn run_code(run: u32) -> u8 {
    const SMALL: [u8; 64] = small(LL);
    if run < 64 {
        SMALL[run as usize]
    } else {
        run.ilog2() as u8 + 19
    }
}
/// The code of a match length.
#[inline(always)]
pub(super) fn len_code(len: u32) -> u8 {
    const SMALL: [u8; 131] = small(ML);
    if len < 131 {
        SMALL[len as usize]
    } else {
        (len - 3).ilog2() as u8 + 36
    }
}
const fn small<const N: usize>(table: &[usize]) -> [u8; N] {
    let mut out = [0; N];
    let mut code = 0;
    let mut n = table[0];
    while n < N {
        while table[code + 1] <= n {
            code += 1;
        }
        out[n] = code as u8;
        n += 1;
    }
    out
}

/// The most bits that a Huffman code may have, section 4.2.1.
const LONGEST: usize = 11;

/// Code lengths of at most 11 bits, or none for fewer than two symbols.
fn lengths(counts: &[u32]) -> Option<[u8; 256]> {
    // A count and a symbol fit into one number, as a block has 2^17 bytes. The
    // samples for a dictionary can have more.
    let most = counts.iter().copied().max()?;
    let cut = 8u32.saturating_sub(most.leading_zeros());
    let mut order = [0u32; 256];
    let mut n = 0;
    for (symbol, &count) in counts.iter().enumerate().filter(|(_, &n)| n != 0) {
        order[n] = (count >> cut).max(1) << 8 | symbol as u32;
        n += 1;
    }
    let order = &mut order[..n];
    order.sort_unstable();
    if n < 2 {
        return None;
    }
    // Join the two lightest trees until one is left. The joined ones come out
    // in the order of their weights, so two queues are enough.
    let mut weights = [0u32; 512];
    let mut parents = [0u16; 512];
    for (weight, entry) in weights.iter_mut().zip(&*order) {
        *weight = entry >> 8;
    }
    let (mut leaf, mut tree) = (0, n);
    for id in n..2 * n - 1 {
        for _ in 0..2 {
            let from = if leaf < n && (tree == id || weights[leaf] <= weights[tree]) {
                &mut leaf
            } else {
                &mut tree
            };
            weights[id] += weights[*from];
            parents[*from] = id as u16;
            *from += 1;
        }
    }
    let mut depth = [0usize; 512];
    for id in (0..2 * n - 2).rev() {
        depth[id] = depth[usize::from(parents[id])] + 1;
    }
    let depth = &mut depth[..n];
    // Cut the longest codes, and make up for the room that this takes: first
    // with the rarest symbols that still have a shorter code, then back.
    let full = 1usize << LONGEST;
    depth.iter_mut().for_each(|d| *d = (*d).min(LONGEST));
    let mut room: usize = depth.iter().map(|d| full >> d).sum();
    while room > full {
        let longest = depth.iter().copied().filter(|&d| d < LONGEST).max()?;
        let i = depth.iter().position(|&d| d == longest)?;
        depth[i] += 1;
        room -= full >> depth[i];
    }
    while room < full {
        let i = depth.iter().rposition(|&d| d == LONGEST)?;
        depth[i] -= 1;
        room += 1;
    }
    let mut out = [0; 256];
    for (entry, depth) in order.iter().zip(depth) {
        out[*entry as usize & 255] = *depth as u8;
    }
    Some(out)
}

/// Section 4.2.1.2: weights with two alternating FSE states.
fn squeeze(weights: &[u8]) -> Option<Vec<u8>> {
    let mut counts = [0; 12];
    weights.iter().for_each(|&w| counts[usize::from(w)] += 1);
    let used = counts.iter().rposition(|&n| n != 0)? + 1;
    let counts = &counts[..used];
    let n = weights.len();
    if n < 3 || counts.iter().filter(|&&c| c != 0).count() < 2 {
        return None;
    }
    let log = (n.ilog2() as usize).clamp(5, 6);
    let fitted = normalize(counts, log);
    let mut out = describe(&fitted, log);
    let coding = Coding::new(&fitted, log);
    let mut data = [0; 512];
    let mut bits = Bits::new(&mut data);
    let mut state = [0; 2];
    for (i, &w) in weights.iter().enumerate().rev() {
        let s = &mut state[i % 2];
        *s = if i + 2 >= n {
            coding.last(w)
        } else {
            coding.step(w, *s, &mut bits)
        };
        bits.flush();
    }
    for s in [state[1], state[0]] {
        bits.put(s - (1 << log), log as u32);
    }
    let n = bits.close();
    out.extend(&data[..n]);
    (out.len() < 128).then_some(out)
}

/// The code of each byte, with its length from bit 16.
type Codes = [u32; 256];

/// A Huffman tree's description (section 4.2.1), and its codes.
fn tree(counts: &[u32; 256]) -> Option<(Vec<u8>, Codes)> {
    let lengths = lengths(counts)?;
    let log = lengths.iter().copied().max()?;
    let weights = lengths.map(|n| if n == 0 { 0 } else { log + 1 - n });
    // The last weight is implied.
    let last = weights.iter().rposition(|&w| w != 0)?;
    let shown = &weights[..last];
    let mut body = Vec::new();
    match squeeze(shown) {
        Some(data) if last > 128 || data.len() < last.div_ceil(2) => {
            body.push(data.len() as u8);
            body.extend(data);
        }
        _ if last <= 128 => {
            body.push(127 + last as u8);
            let pair = |w: &[u8]| w[0] << 4 | w.get(1).copied().unwrap_or(0);
            body.extend(shown.chunks(2).map(pair));
        }
        _ => return None,
    }
    // Section 4.2.1.3: codes rise with the weight, then with the symbol.
    let mut next = [0u32; 14];
    for &weight in &weights {
        next[usize::from(weight) + 1] += 1;
    }
    next[1] = 0;
    for weight in 1..=usize::from(log) {
        next[weight + 1] = (next[weight] + next[weight + 1]) >> 1;
    }
    let mut codes = [0; 256];
    for (code, &weight) in codes.iter_mut().zip(&weights).filter(|(_, &w)| w != 0) {
        let next = &mut next[usize::from(weight)];
        *code = *next | u32::from(log + 1 - weight) << 16;
        *next += 1;
    }
    Some((body, codes))
}

/// Add one to each count, so that a table has every symbol.
fn all<const N: usize>(counts: &[u32; N]) -> [u32; N] {
    counts.map(|n| 8 * n + 1)
}

/// The tables of a dictionary (section 5): literals, then the codes of
/// offsets, match lengths, and literal lengths.
pub(super) fn tables(literals: &[u32; 256], codes: &[Vec<u32>; 3]) -> Vec<u8> {
    let mut literals = all(literals);
    let mut out = loop {
        if let Some((head, _)) = tree(&literals) {
            break head;
        }
        // Weights that vary too much, or not at all, have no description.
        literals.iter_mut().for_each(|n| *n = *n / 4 + 1);
        literals[usize::from(b' ')] += literals.iter().sum::<u32>() / 16;
    };
    for (counts, log) in codes.iter().zip([8, 9, 9]) {
        let log = if counts.iter().all(|&n| n == 0) {
            6
        } else {
            log
        };
        let counts: Vec<u32> = counts.iter().map(|n| 8 * n + 1).collect();
        out.extend(describe(&normalize(&counts, log), log));
    }
    out
}

/// How often each byte occurs.
pub(super) fn count(data: &[u8]) -> [u32; 256] {
    // Equal bytes in a row would wait for each other in a single table.
    let mut lanes = [[0u32; 256]; 4];
    let [a, b, c, d] = &mut lanes;
    let mut chunks = data.chunks_exact(8);
    for eight in &mut chunks {
        let v = u64::from_le_bytes(eight.try_into().unwrap());
        let add = |lane: &mut [u32; 256], shift: u32| {
            let n = &mut lane[(v >> shift) as usize & 255];
            *n = n.wrapping_add(1);
        };
        add(a, 0);
        add(b, 8);
        add(c, 16);
        add(d, 24);
        add(a, 32);
        add(b, 40);
        add(c, 48);
        add(d, 56);
    }
    for &byte in chunks.remainder() {
        a[usize::from(byte)] += 1;
    }
    std::array::from_fn(|i| a[i] + b[i] + c[i] + d[i])
}

/// Whether some of the data look like noise, where no byte is common.
fn is_noise(data: &[u8]) -> bool {
    const PIECE: usize = 1024;
    if data.len() < 8 * PIECE {
        return false;
    }
    let mut counts = [0u32; 256];
    for piece in data.chunks(data.len() / 4).take(4) {
        for &byte in &piece[..PIECE] {
            counts[usize::from(byte)] += 1;
        }
    }
    // Each byte is expected 16 times, and of 256 one can come up 32 times.
    counts.iter().all(|&n| n < 34)
}

/// Write one stream, and return its size.
fn stream(literals: &[u8], codes: &Codes, out: &mut [u8]) -> usize {
    let mut bits = Bits::new(out);
    let mut chunks = literals.rchunks_exact(5);
    for five in &mut chunks {
        // Five codes have 55 bits at most, and 7 can be held.
        for &byte in five.iter().rev() {
            let code = codes[usize::from(byte)];
            bits.put(code & 0xffff, code >> 16);
        }
        bits.flush();
    }
    for &byte in chunks.remainder().iter().rev() {
        let code = codes[usize::from(byte)];
        bits.put(code & 0xffff, code >> 16);
    }
    bits.close()
}

/// How often each literal and each code occurs in a piece of a block.
#[derive(Clone)]
struct Counts {
    literals: [u32; 256],
    codes: [[u32; 64]; 3],
}
impl Counts {
    fn with(&self, next: &Self) -> Self {
        let mut sum = self.clone();
        let add = |a: &mut [u32], b: &[u32]| a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
        add(&mut sum.literals, &next.literals);
        for (a, b) in sum.codes.iter_mut().zip(&next.codes) {
            add(a, b);
        }
        sum
    }
    /// About how many bits a block with these takes, tables included.
    fn price(&self) -> u32 {
        let [runs, offsets, lens] = &self.codes;
        let sum =
            entropy(&self.literals, 5) + entropy(runs, 7) + entropy(offsets, 7) + entropy(lens, 7);
        sum + 8 * 12
    }
}
/// The bits that codes of a kind take: 0 for literal lengths, 1 for offsets, and 2 for match
/// lengths. That is with a table of their own, or with the standard one where that is less, as
/// the second value tells.
pub(super) fn price_of_codes(kind: usize, counts: &[u32; 64]) -> (u32, bool) {
    let own = entropy(counts, 7);
    let (shares, log) = Table::standard(kind);
    if counts[shares.len()..].iter().any(|&n| n != 0) {
        return (own, false);
    }
    let bits = |(&n, &share): (&u32, &i32)| {
        n.wrapping_mul(((log as u32) << 8) - log2(share.max(1) as u32))
    };
    let standard = counts.iter().zip(shares).map(bits).sum::<u32>() >> 8;
    (own.min(standard), standard < own)
}
/// The bits that literals take, and whether they do so as they are.
pub(super) fn price_of_literals(counts: &[u32; 256]) -> (u32, bool) {
    let plain = 8 * counts.iter().sum::<u32>();
    let own = entropy(counts, 5);
    (own.min(plain), plain < own)
}
/// The bits that symbols take at best, and `each` more for every one of them
/// that a table lists.
pub(super) fn entropy(counts: &[u32], each: u32) -> u32 {
    let (mut total, mut sum, mut distinct) = (0u32, 0u32, 0);
    for &n in counts {
        if n != 0 {
            // At most 2^17 times 17 bits, in 256ths of one: 30 bits.
            sum = sum.wrapping_add(n.wrapping_mul(log2(n)));
            total = total.wrapping_add(n);
            distinct += 1;
        }
    }
    if total == 0 {
        return 0;
    }
    (total.wrapping_mul(log2(total)).saturating_sub(sum) >> 8) + each * distinct
}
/// The logarithm of a number that is not zero, in 256ths.
#[inline(always)]
fn log2(n: u32) -> u32 {
    let shift = 31 - n.leading_zeros();
    // The top nine bits, of which the first is always set.
    let top = (n << (31 - shift)) >> 23;
    (shift << 8) + u32::from(FINE[top as usize & 255])
}
/// The logarithm of 1 + n / 256, in 256ths.
const FINE: [u8; 256] = {
    let mut out = [0; 256];
    let mut n = 0;
    while n < 256 {
        // Square the number eight times: each time tells one more bit.
        let mut x = (256 + n as u64) << 22;
        let mut bit = 0;
        while bit < 8 {
            x = (x * x) >> 30;
            out[n] <<= 1;
            if x >= 2 << 30 {
                x >>= 1;
                out[n] |= 1;
            }
            bit += 1;
        }
        n += 1;
    }
    out
};

/// A piece of a block: where its sequences, literals, and bytes end.
struct Piece {
    ends: [usize; 3],
    counts: Counts,
    price: u32,
}

/// What a dictionary leaves to the first block.
pub(super) struct Known {
    tree: Codes,
    tables: [Box<Coding>; 3],
}
impl Known {
    /// `tables` are those of literal lengths, offsets, and match lengths.
    pub fn new(tree: &Tree, tables: [&Table; 3]) -> Result<Self> {
        Ok(Self {
            tree: tree.codes()?,
            tables: tables.map(|table| Box::new(Coding::of(table))),
        })
    }
}

/// Writes blocks, and knows the tables that the last one left to the next.
pub(super) struct Packer {
    room: Box<[u8]>,
    /// The codes of each sequence.
    codes: Vec<[u8; 4]>,
    /// The pieces of the last block, for their memory.
    pieces: Vec<Piece>,
    tree: Option<Codes>,
    tables: [Option<Box<Coding>>; 3],
    /// Store literals as they are.
    pub plain: bool,
}

impl Packer {
    pub fn new() -> Self {
        // A sequence takes 12 bytes at most, for 3 bytes or more of the block.
        let room = vec![0; 4 * BLOCK + 1024].into_boxed_slice();
        Self {
            room,
            codes: Vec::new(),
            pieces: Vec::new(),
            tree: None,
            tables: [None, None, None],
            plain: false,
        }
    }
    /// Start a frame, or a part of one that does not know what precedes it.
    pub fn reset(&mut self) {
        self.tree = None;
        self.tables = [None, None, None];
    }

    /// Start a frame that has a dictionary.
    pub fn learn(&mut self, known: &Known) {
        self.tree = Some(known.tree);
        self.tables = known.tables.clone().map(Some);
    }

    /// Append literals with a Huffman tree, when that is smaller than storing
    /// them. Returns the new tree, if any.
    fn huffman(
        &mut self,
        literals: &[u8],
        counts: &[u32; 256],
        out: &mut Vec<u8>,
    ) -> Option<Option<Codes>> {
        let few = literals.len() < if self.tree.is_none() { 64 } else { 8 };
        if self.plain || few || is_noise(literals) {
            return None;
        }
        let size = |codes: &Codes| {
            let mut bits = 0;
            for (&n, code) in counts.iter().zip(codes).filter(|(&n, _)| n != 0) {
                if *code == 0 {
                    return usize::MAX;
                }
                bits += n as usize * (code >> 16) as usize;
            }
            bits / 8
        };
        let old = self.tree.as_ref().map_or(usize::MAX, size);
        // A tree for a few bytes is larger than what it saves.
        let new = if literals.len() < 64 {
            None
        } else {
            tree(counts)
        };
        let new = new.filter(|(head, codes)| head.len() + size(codes) < old);
        let (kind, head, codes) = match &new {
            Some((head, codes)) => (2, &head[..], codes),
            None if old < literals.len() => (3, &[][..], self.tree.as_ref()?),
            None => return None,
        };
        let n = literals.len();
        let four = n >= 256;
        let room = &mut self.room;
        let mut at = head.len();
        room[..at].copy_from_slice(head);
        if four {
            let jump = at;
            at += 6;
            for (i, part) in literals.chunks(n.div_ceil(4)).enumerate() {
                let size = stream(part, codes, &mut room[at..]);
                if i < 3 {
                    let size = u16::try_from(size).ok()?;
                    room[jump + 2 * i..][..2].copy_from_slice(&size.to_le_bytes());
                }
                at += size;
            }
        } else {
            at += stream(literals, codes, &mut room[at..]);
        }
        let (format, size) = match n.max(at) {
            ..=0x3ff => (usize::from(four), 3),
            0x400..=0x3fff => (2, 4),
            _ => (3, 5),
        };
        if size + at >= n {
            return None;
        }
        let width = size * 4 - 2;
        let head = kind | format << 2 | n << 4 | at << (4 + width);
        out.extend_from_slice(&head.to_le_bytes()[..size]);
        out.extend_from_slice(&room[..at]);
        Some(new.map(|(_, codes)| codes))
    }

    /// Append the sequences, whose codes start at `first`. Returns the new
    /// tables.
    fn sequences(
        &mut self,
        list: &[Sequence],
        first: usize,
        counts: &[[u32; 64]; 3],
        out: &mut Vec<u8>,
    ) -> [Option<Box<Coding>>; 3] {
        let n = list.len();
        match n {
            0..=127 => out.push(n as u8),
            128..=0x7eff => out.extend([128 + (n >> 8) as u8, n as u8]),
            _ => {
                out.push(255);
                out.extend_from_slice(&(n - 0x7f00).to_le_bytes()[..2]);
            }
        }
        let Some(end) = list.last() else {
            return [None, None, None];
        };
        let choices: [_; 3] =
            std::array::from_fn(|i| choose(i, &counts[i], n as u32, self.tables[i].as_deref()));
        out.push(choices[0].mode << 6 | choices[1].mode << 4 | choices[2].mode << 2);
        for choice in &choices {
            out.extend_from_slice(&choice.header);
        }
        let new = choices.map(|choice| choice.coding);
        let table = |i: usize| new[i].as_ref().or(self.tables[i].as_ref());
        let (Some(runs), Some(offsets), Some(lens)) = (table(0), table(1), table(2)) else {
            unreachable!("a table is new, or the old one was chosen")
        };
        // The stream is read from its end, so write the last sequence first.
        let mut bits = Bits::new(&mut self.room);
        let all = &self.codes[first..first + n];
        let codes = all[n - 1];
        let mut run = runs.last(codes[0]);
        let mut offset = offsets.last(codes[1]);
        let mut len = lens.last(codes[2]);
        bits.extra(end, codes);
        for (s, &codes) in list[..n - 1].iter().zip(all).rev() {
            offset = offsets.step(codes[1], offset, &mut bits);
            len = lens.step(codes[2], len, &mut bits);
            run = runs.step(codes[0], run, &mut bits);
            bits.extra(s, codes);
        }
        for (state, table) in [(len, lens), (offset, offsets), (run, runs)] {
            bits.put(state - (1 << table.log), table.log);
        }
        let n = bits.close();
        out.extend_from_slice(&self.room[..n]);
        new
    }

    /// Divide a block where its two sides differ enough to pay for a second
    /// set of tables.
    fn divide(&mut self, found: &Sequences, size: usize, most: usize) -> Vec<Piece> {
        let (list, literals) = (&found.list, found.literals());
        self.codes.resize(list.len(), [0; 4]);
        let mut pieces = std::mem::take(&mut self.pieces);
        pieces.clear();
        let mut from = 0;
        let mut ends = [0usize; 3];
        let mut codes = [[0u32; 64]; 3];
        let share = size / most;
        let mut goal = if most > 1 { share } else { usize::MAX };
        for (s, these) in list.iter().zip(&mut self.codes) {
            let all = [
                run_code(s.run),
                31 - s.offset.leading_zeros() as u8,
                len_code(s.len),
                0,
            ];
            // In one piece, so that it can be read in one piece soon.
            *these = u32::from_le_bytes(all).to_le_bytes();
            for (counts, code) in codes.iter_mut().zip(all) {
                let n = &mut counts[usize::from(code) & 63];
                *n = n.wrapping_add(1);
            }
            ends[0] = ends[0].wrapping_add(1);
            ends[1] = ends[1].wrapping_add(s.run as usize);
            ends[2] = ends[2].wrapping_add(s.run.wrapping_add(s.len) as usize);
            if ends[2] >= goal {
                pieces.push(Piece {
                    ends,
                    counts: Counts {
                        literals: count(&literals[from..ends[1]]),
                        codes: std::mem::replace(&mut codes, [[0; 64]; 3]),
                    },
                    price: 0,
                });
                from = ends[1];
                let next = (pieces.len() + 1) * share;
                goal = if pieces.len() + 1 < most {
                    next
                } else {
                    usize::MAX
                };
            }
        }
        let rest = Counts {
            literals: count(&literals[from..]),
            codes,
        };
        let ends = [list.len(), literals.len(), size];
        match pieces.last_mut() {
            // Bytes without a sequence belong to the piece before.
            Some(last) if last.ends[0] == list.len() => {
                last.counts = last.counts.with(&rest);
                last.ends = ends;
            }
            _ => pieces.push(Piece {
                ends,
                counts: rest,
                price: 0,
            }),
        }
        if pieces.len() == 1 {
            return pieces;
        }
        pieces.iter_mut().for_each(|p| p.price = p.counts.price());
        let join = |a: &Piece, b: &Piece| {
            let counts = a.counts.with(&b.counts);
            let price = counts.price();
            let ends = b.ends;
            Piece {
                ends,
                counts,
                price,
            }
        };
        let mut joined: Vec<Piece> = pieces.windows(2).map(|p| join(&p[0], &p[1])).collect();
        // Join the two that lose least by it, until each would lose.
        while !joined.is_empty() {
            let loss = |i: &usize| {
                let apart = pieces[*i].price + pieces[*i + 1].price;
                i64::from(joined[*i].price) - i64::from(apart)
            };
            let Some(i) = (0..joined.len()).min_by_key(loss).filter(|i| loss(i) <= 0) else {
                break;
            };
            pieces[i] = joined.remove(i);
            pieces.remove(i + 1);
            if i > 0 {
                joined[i - 1] = join(&pieces[i - 1], &pieces[i]);
            }
            if i < joined.len() {
                joined[i] = join(&pieces[i], &pieces[i + 1]);
            }
        }
        pieces
    }

    /// Append what was found in `size` bytes as compressed blocks, up to `most` of
    /// them. The last one can end the frame. False means that storing them
    /// is as good, and that `out` has garbage at its end.
    pub fn pack(
        &mut self,
        found: &Sequences,
        size: usize,
        most: usize,
        end: bool,
        out: &mut Vec<u8>,
    ) -> bool {
        if found.list.is_empty() && is_noise(found.literals()) {
            return false;
        }
        let start = out.len();
        let pieces = self.divide(found, size, most);
        let mut from = [0; 3];
        for (i, piece) in pieces.iter().enumerate() {
            let head = out.len();
            out.extend([0; 3]);
            self.piece(found, from, piece, out);
            let last = end && i + 1 == pieces.len();
            let shown = (out.len() - head - 3) << 3 | 2 << 1 | usize::from(last);
            out[head..head + 3].copy_from_slice(&shown.to_le_bytes()[..3]);
            from = piece.ends;
        }
        self.pieces = pieces;
        if out.len() - start >= size + 3 {
            // The decoder will not see the new tables.
            self.reset();
            return false;
        }
        true
    }

    /// Append the contents of a compressed block.
    fn piece(&mut self, found: &Sequences, from: [usize; 3], piece: &Piece, out: &mut Vec<u8>) {
        let literals = &found.literals()[from[1]..piece.ends[1]];
        let n = literals.len();
        let start = out.len();
        let short = |kind: usize, out: &mut Vec<u8>| match n {
            ..=31 => out.push((kind | n << 3) as u8),
            32..=4095 => out.extend_from_slice(&(kind | 4 | n << 4).to_le_bytes()[..2]),
            _ => out.extend_from_slice(&(kind | 12 | n << 4).to_le_bytes()[..3]),
        };
        if n > 1 && piece.counts.literals[usize::from(literals[0])] as usize == n {
            short(1, out);
            out.push(literals[0]);
        } else if let Some(new) = self.huffman(literals, &piece.counts.literals, out) {
            if new.is_some() {
                self.tree = new;
            }
        } else {
            out.truncate(start);
            short(0, out);
            out.extend_from_slice(literals);
        }
        let list = &found.list[from[0]..piece.ends[0]];
        let new = self.sequences(list, from[0], &piece.counts.codes, out);
        for (old, new) in self.tables.iter_mut().zip(new) {
            if new.is_some() {
                *old = new;
            }
        }
    }
}

/// The bits that follow each code.
pub(super) const EXTRA_LL: [u8; 64] = widths(LL);
pub(super) const EXTRA_ML: [u8; 64] = widths(ML);
const fn widths(table: &[usize]) -> [u8; 64] {
    let mut out = [0; 64];
    let mut code = 0;
    while code + 1 < table.len() {
        out[code] = (table[code + 1] - table[code]).ilog2() as u8;
        code += 1;
    }
    out
}

#[test]
fn a_cut_huffman_code_is_complete() {
    // Counts like Fibonacci's give the longest codes there are.
    let mut counts = [0u32; 256];
    let (mut a, mut b) = (1u32, 1u32);
    for (i, n) in counts.iter_mut().enumerate() {
        *n = a;
        if i < 30 {
            (a, b) = (b, a + b);
        }
    }
    for used in [2, 3, 12, 13, 31, 256] {
        let mut some = [0; 256];
        some[..used].copy_from_slice(&counts[..used]);
        let lengths = lengths(&some).unwrap();
        let room: usize = lengths
            .iter()
            .filter(|&&n| n != 0)
            .map(|&n| 2048 >> n)
            .sum();
        assert_eq!(room, 2048, "{used}");
        assert!(lengths.iter().all(|&n| n <= 11));
    }
}

#[test]
fn codes_of_lengths_agree_with_their_tables() {
    for n in 0..131_072u32 {
        let code = |table: &[usize], n: u32| table.partition_point(|&x| x <= n as usize) - 1;
        assert_eq!(usize::from(run_code(n)), code(LL, n));
        assert_eq!(usize::from(len_code(n + 3)), code(ML, n + 3));
        for (value, table, width) in [
            (n, LL, EXTRA_LL[usize::from(run_code(n))]),
            (n + 3, ML, EXTRA_ML[usize::from(len_code(n + 3))]),
        ] {
            let rest = value as usize - table[code(table, value)];
            let low = if table[0] == 0 { value } else { value - 3 };
            assert_eq!(rest, low as usize & ((1 << width) - 1));
        }
    }
}
