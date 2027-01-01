use super::*;
use search::{Text, BLOCK, FULL};
use std::cell::Cell;

// Invert the RFC 1951 length table once. Distances have two codes per
// power of two after the four singletons, selected by the next highest bit.
const LENGTH_CODE: [u8; 259] = {
    let mut codes = [0; 259];
    let mut i = 1;
    while i < LENGTH.len() {
        let mut n = LENGTH[i];
        while n < 259 {
            codes[n] = i as u8;
            n += 1;
        }
        i += 1;
    }
    codes
};

fn distance_code(distance: usize) -> usize {
    let d = distance - 1;
    if d < 4 {
        return d;
    }
    let high = d.ilog2() as usize;
    2 * high + ((d >> (high - 1)) & 1)
}

/// A byte as it stands, or a copy of earlier text: its length in the upper half,
/// and its distance less one in the lower.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Token(u32);
impl Token {
    #[inline(always)]
    pub fn byte(byte: u8) -> Self {
        Self(byte.into())
    }
    #[inline(always)]
    pub fn copy(len: usize, distance: usize) -> Self {
        Self((len << 16 | (distance - 1)) as u32)
    }
}

/// What a block holds, and how often each of its codes occurs.
pub(super) struct Block {
    pub tokens: Vec<Token>,
    literals: [u32; 286],
    distances: [u32; 30],
}
impl Default for Block {
    fn default() -> Self {
        let mut block = Self {
            tokens: Vec::new(),
            literals: [0; 286],
            distances: [0; 30],
        };
        block.clear();
        block
    }
}

/// Storage that one stream leaves for the next, so that packing many small
/// files doesn't ask for it each time.
#[derive(Default)]
struct Storage {
    text: Text,
    block: Block,
    bits: Vec<u8>,
}
thread_local!(static STORAGE: Cell<Option<Storage>> = const { Cell::new(None) });

impl Block {
    pub fn clear(&mut self) {
        self.tokens.clear();
        self.literals.fill(0);
        self.literals[256] = 1;
        self.distances.fill(0);
    }
    #[inline(always)]
    pub fn byte(&mut self, byte: u8) {
        self.tokens.push(Token::byte(byte));
        self.literals[usize::from(byte)] += 1;
    }
    #[inline(always)]
    pub fn copy(&mut self, len: usize, distance: usize) {
        self.tokens.push(Token::copy(len, distance));
        self.literals[257 + usize::from(LENGTH_CODE[len])] += 1;
        self.distances[distance_code(distance)] += 1;
    }

    /// Write the block with the codes that make it the smallest, or say that it is
    /// no smaller than `size` bytes that are stored.
    fn best(&self, size: usize, bits: &mut Bits) -> io::Result<bool> {
        let fixed = self.cost(&FIXED, &[5; 32]);
        let lit = &lengths(&self.literals, 15)[..286];
        let dist = &lengths(&self.distances, 15)[..30];
        let header = Header::new(lit, dist)?;
        let dynamic = header.size() + self.cost(lit, dist);
        if fixed.min(dynamic) >= (size + 4) * 8 {
            return Ok(false);
        }
        if fixed <= dynamic {
            bits.put(1, 2);
            self.write(bits, &FIXED, &[5; 32])?;
        } else {
            bits.put(2, 2);
            header.write(bits);
            self.write(bits, lit, dist)?;
        }
        Ok(true)
    }

    fn cost(&self, l: &[u8], d: &[u8]) -> usize {
        let mut sum = 0;
        for (i, &freq) in self.literals.iter().enumerate() {
            let extra = if i < 257 { 0 } else { EXTRA[i - 257] };
            sum += freq as usize * usize::from(l[i] + extra);
        }
        for (i, &freq) in self.distances.iter().enumerate() {
            sum += freq as usize * usize::from(d[i] + dist_extra(i));
        }
        sum
    }
    fn write(&self, w: &mut Bits, l: &[u8], d: &[u8]) -> io::Result<()> {
        let lit = canonical(l, false)?;
        let dst = canonical(d, false)?;
        for &Token(token) in &self.tokens {
            let len = (token >> 16) as usize;
            if len == 0 {
                let byte = token as usize & 255;
                w.put(lit[byte].into(), l[byte]);
                continue;
            }
            let i = usize::from(LENGTH_CODE[len]);
            let code = u32::from(lit[i + 257]) | ((len - LENGTH[i]) as u32) << l[i + 257];
            w.put(code, l[i + 257] + EXTRA[i]);
            let distance = (token & 0xffff) as usize + 1;
            let j = distance_code(distance);
            let code = u32::from(dst[j]) | ((distance - DIST[j]) as u32) << d[j];
            w.put(code, d[j] + dist_extra(j));
        }
        w.put(lit[256].into(), l[256]);
        w.drain_bytes();
        Ok(())
    }
}

// Huffman, "A Method for the Construction of Minimum-Redundancy
// Codes" (1952). The sums come up in order, so two queues hold what is left:
// the sorted symbols, and the sums. Rebalance over-deep trees by rounding
// nonzero weights up after division by two, until the RFC 1951 length bound
// holds. A symbol comes before a sum of the same weight.
fn lengths(freq: &[u32], limit: u8) -> [u8; 288] {
    let mut order = [(0, 0); 288];
    let mut used = 0;
    for (symbol, &weight) in freq.iter().enumerate() {
        if weight != 0 {
            order[used] = (weight, symbol as u16);
            used += 1;
        }
    }
    // A code needs two symbols.
    for (symbol, &weight) in freq[..2].iter().enumerate() {
        if used < 2 && weight == 0 {
            order[used] = (1, symbol as u16);
            used += 1;
        }
    }
    let order = &mut order[..used];
    let mut lengths = [0; 288];
    loop {
        order.sort_unstable();
        let mut sums = [0u32; 288];
        // The sum that each symbol and each sum went into.
        let mut into = [[0u16; 288]; 2];
        let (mut leaf, mut inner) = (0, 0);
        for sum in 0..used - 1 {
            for _ in 0..2 {
                let first = leaf < used && (inner == sum || order[leaf].0 <= sums[inner]);
                let (weight, side, at) = if first {
                    (order[leaf].0, 0, &mut leaf)
                } else {
                    (sums[inner], 1, &mut inner)
                };
                sums[sum] += weight;
                into[side][*at] = sum as u16;
                *at += 1;
            }
        }
        let mut depths = [0u8; 288];
        for sum in (0..used - 2).rev() {
            depths[sum] = depths[usize::from(into[1][sum])].saturating_add(1);
        }
        let mut longest = 0;
        for (&(_, symbol), &sum) in order.iter().zip(&into[0]) {
            let depth = depths[usize::from(sum)].saturating_add(1);
            lengths[usize::from(symbol)] = depth;
            longest = longest.max(depth);
        }
        if longest <= limit {
            return lengths;
        }
        for (weight, _) in order.iter_mut() {
            *weight = weight.div_ceil(2);
        }
    }
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    pending: u64,
    count: u8,
}
impl Bits {
    // At most 31 pending bits and 32 new bits fit in one word.
    #[inline]
    fn put(&mut self, value: u32, len: u8) {
        self.pending |= u64::from(value) << self.count;
        self.count += len;
        if self.count >= 32 {
            self.bytes
                .extend_from_slice(&(self.pending as u32).to_le_bytes());
            self.pending >>= 32;
            self.count -= 32;
        }
    }
    fn drain_bytes(&mut self) {
        while self.count >= 8 {
            self.bytes.push(self.pending as u8);
            self.pending >>= 8;
            self.count -= 8;
        }
    }
    fn align(&mut self) {
        self.drain_bytes();
        self.put(0, (8 - self.count) % 8);
        self.drain_bytes();
    }
    // The part of a stored block after its kind (§3.2.4).
    fn stored(&mut self, bytes: &[u8]) {
        self.align();
        let len = bytes.len() as u16;
        self.put(len.into(), 16);
        self.put((!len).into(), 16);
        self.drain_bytes();
        self.bytes.extend_from_slice(bytes);
    }
}

// RFC 1951 §3.2.7. Runs may cross the alphabet boundary.
struct Header {
    /// How many codes there are of each kind.
    counts: [usize; 3],
    /// A symbol, and extra bits with how many those are.
    runs: [(u8, u8, u8); 316],
    used: usize,
    lengths: [u8; 288],
    codes: [u16; 288],
}
impl Header {
    fn new(l: &[u8], d: &[u8]) -> io::Result<Self> {
        let nl = l.iter().rposition(|&x| x != 0).unwrap() + 1;
        let nd = d.iter().rposition(|&x| x != 0).unwrap() + 1;
        let mut values = [0; 316];
        values[..nl].copy_from_slice(&l[..nl]);
        values[nl..nl + nd].copy_from_slice(&d[..nd]);
        let values = &values[..nl + nd];
        let mut runs = [(0, 0, 0); 316];
        let mut used = 0;
        let mut freqs = [0; 19];
        let mut pos = 0;
        while pos < values.len() {
            let v = values[pos];
            let n = values[pos..].iter().take_while(|&&b| b == v).count();
            let (symbol, len, base, extra) = if v == 0 && n >= 11 {
                (18, n.min(138), 11, 7)
            } else if v == 0 && n >= 3 {
                (17, n.min(10), 3, 3)
            } else if pos > 0 && v == values[pos - 1] && n >= 3 {
                (16, n.min(6), 3, 2)
            } else {
                (v, 1, 1, 0)
            };
            runs[used] = (symbol, (len - base) as u8, extra);
            used += 1;
            freqs[usize::from(symbol)] += 1;
            pos += len;
        }
        let lengths = lengths(&freqs, 7);
        let codes = canonical(&lengths, true)?;
        let nc = (ORDER.iter().rposition(|&i| lengths[i] != 0).unwrap() + 1).max(4);
        Ok(Self {
            counts: [nl, nd, nc],
            runs,
            used,
            lengths,
            codes,
        })
    }
    fn runs(&self) -> &[(u8, u8, u8)] {
        &self.runs[..self.used]
    }
    /// How many bits it takes.
    fn size(&self) -> usize {
        let bits = |&(symbol, _, extra): &(u8, u8, u8)| self.lengths[usize::from(symbol)] + extra;
        14 + 3 * self.counts[2]
            + self
                .runs()
                .iter()
                .map(|r| usize::from(bits(r)))
                .sum::<usize>()
    }
    fn write(&self, w: &mut Bits) {
        let [nl, nd, nc] = self.counts;
        w.put((nl - 257) as u32, 5);
        w.put((nd - 1) as u32, 5);
        w.put((nc - 4) as u32, 4);
        for &i in &ORDER[..nc] {
            w.put(self.lengths[i].into(), 3)
        }
        for &(symbol, value, n) in self.runs() {
            let symbol = usize::from(symbol);
            w.put(self.codes[symbol].into(), self.lengths[symbol]);
            w.put(value.into(), n);
        }
    }
}

// GNU gzip manual, --rsyncable. Our boundary policy selects the
// strongest fingerprint in a 4 to 16 KiB range. Shifting one bit per
// byte forgets the prefix after 32 bytes. An insertion before the range
// then usually selects the same byte. A block can repeat text from the window
// ahead of it, so the blocks are the same again once a window has passed since
// the edit. The multiplier is the fractional golden ratio scaled to a u32
// (multiplicative hashing).
fn restart(data: &[u8]) -> usize {
    let mut hash = 0u32;
    let mut best = 0;
    let mut end = data.len();
    for (i, &byte) in data.iter().take(16 * 1024).enumerate() {
        hash = (hash << 1).wrapping_add(u32::from(byte).wrapping_mul(0x9e3779b9));
        if i + 1 >= 4 * 1024 && hash > best {
            best = hash;
            end = i + 1;
        }
    }
    end
}

pub(super) fn deflate(
    input: &mut impl Read,
    out: &mut impl Write,
    header: &[u8],
    level: u8,
    format: Format,
    stats: &mut Stats,
    rsyncable: bool,
) -> io::Result<()> {
    // A block, one byte of lookahead for BFINAL, and at most one preceding
    // window. No dependence on read boundaries.
    let Storage {
        mut text,
        mut block,
        bits: bytes,
    } = STORAGE.take().unwrap_or_default();
    text.restart();
    // Each part of the output is one write, with the header and the trailer.
    let mut start = 0;
    let mut bits = Bits {
        bytes,
        ..Bits::default()
    };
    bits.bytes.extend(header);
    loop {
        loop {
            let room = text.room(start);
            if room.is_empty() {
                break;
            }
            match input.read(room) {
                Ok(0) => break,
                Ok(n) => text.end += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => return Err(e),
            }
        }
        let end = if rsyncable {
            start + restart(&text.bytes()[start..text.end.min(start + BLOCK)])
        } else {
            text.end.min(start + BLOCK)
        };
        let last = end == text.end;
        stats.update(format, &text.bytes()[start..end]);
        bits.put(u32::from(last), 1);
        let mut stored = true;
        if level != 0 {
            text.parse(start, end, level, &mut block);
            stored = !block.best(end - start, &mut bits)?;
        }
        if stored {
            bits.put(0, 2);
            bits.stored(&text.bytes()[start..end]);
        }
        if rsyncable && !last && bits.count != 0 {
            // RFC 1951 §3.2.4. An empty stored block ends on a byte
            // boundary without padding the preceding Huffman block.
            bits.put(0, 3);
            bits.stored(&[]);
        }
        if last {
            bits.align();
            stats.trailer(format, &mut bits.bytes);
        }
        out.write_all(&bits.bytes)?;
        bits.bytes.clear();
        if last {
            STORAGE.set(Some(Storage {
                text,
                block,
                bits: bits.bytes,
            }));
            return Ok(());
        }
        start = end;
        if start > FULL {
            start = WINDOW;
            text.slide(end - WINDOW);
        }
    }
}

/// Encodes a zlib stream (RFC 1950) that goes out in parts. Each part ends at a whole
/// byte, and holds all of what went into it.
pub struct Packer {
    /// The window, once the stream has begun.
    text: Option<Box<(Text, Block)>>,
    level: u8,
}
impl Default for Packer {
    fn default() -> Self {
        Self::new()
    }
}
impl Packer {
    pub fn new() -> Self {
        Self::at_level(6)
    }
    /// LEVEL is one from 1 to 9.
    pub fn at_level(level: u8) -> Self {
        Self { text: None, level }
    }
    /// The next part of the stream.
    pub fn pack(&mut self, part: &[u8]) -> io::Result<Vec<u8>> {
        let mut bits = Bits::default();
        if self.text.is_none() {
            bits.bytes.extend([0x78, 0x9c]);
        }
        let (text, block) = &mut **self.text.get_or_insert_default();
        append(text, block, &mut bits, part, self.level, false)?;
        // An empty block ends at a whole byte, whatever is ahead of it.
        bits.put(0, 3);
        bits.stored(&[]);
        Ok(bits.bytes)
    }
    /// Take PART as if it had been packed, for a reader that gets it in another way.
    pub fn learn(&mut self, part: &[u8]) -> io::Result<()> {
        let (text, block) = &mut **self.text.get_or_insert_default();
        append(text, block, &mut Bits::default(), part, 1, false)
    }
}

/// Put the blocks of PART behind what a stream has so far. LAST marks the last one.
fn append(
    text: &mut Text,
    block: &mut Block,
    bits: &mut Bits,
    part: &[u8],
    level: u8,
    last: bool,
) -> io::Result<()> {
    let mut left = part.len();
    for bytes in part.chunks(BLOCK) {
        let start = text.end;
        text.room(start)[..bytes.len()].copy_from_slice(bytes);
        text.end += bytes.len();
        left -= bytes.len();
        bits.put(u32::from(last && left == 0), 1);
        text.parse(start, text.end, level, block);
        if !block.best(bytes.len(), bits)? {
            bits.put(0, 2);
            bits.stored(bytes);
        }
        text.slide(text.end.saturating_sub(WINDOW));
    }
    if last && part.is_empty() {
        bits.put(1, 3);
        bits.stored(&[]);
    }
    Ok(())
}

/// Encodes a gzip member (RFC 1952) that goes out in parts, the last of which ends it. A
/// part can end inside of a byte, whose rest comes with the next part.
pub struct GzipPacker {
    text: Box<(Text, Block)>,
    bits: Bits,
    level: u8,
    stats: Stats,
}
impl GzipPacker {
    /// LEVEL is one from 1 to 9.
    pub fn new(level: u8) -> Self {
        let mut bits = Bits::default();
        // No name and no time, and the byte for an unknown system (section 2.3.1).
        let speed = [0, 4, 0, 0, 0, 0, 0, 0, 0, 2][usize::from(level.min(9))];
        bits.bytes
            .extend([0x1f, 0x8b, 8, 0, 0, 0, 0, 0, speed, 0xff]);
        Self {
            text: Box::default(),
            bits,
            level: level.clamp(1, 9),
            stats: Stats::default(),
        }
    }
    /// The next part of the member. Nothing may come behind the last one.
    pub fn pack(&mut self, part: &[u8], last: bool) -> io::Result<Vec<u8>> {
        let (text, block) = &mut *self.text;
        self.stats.update(Format::Gzip, part);
        append(text, block, &mut self.bits, part, self.level, last)?;
        if last {
            self.bits.align();
            self.stats.trailer(Format::Gzip, &mut self.bits.bytes);
        }
        self.bits.drain_bytes();
        Ok(std::mem::take(&mut self.bits.bytes))
    }
    /// End what went in so far at a whole byte, so that a reader can have all of it now.
    pub fn flush(&mut self) -> Vec<u8> {
        self.bits.put(0, 3);
        self.bits.stored(&[]);
        std::mem::take(&mut self.bits.bytes)
    }
}

/// Text, one byte over and over, and an edit, behind which most of the member is the same.
#[test]
fn restarts_come_back_after_an_edit() {
    let mut state = 1u32;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        state >> 24
    };
    let mut text: Vec<u8> = (0..400_000)
        .map(|_| b"etaoin shrdlu"[next() as usize % 13])
        .collect();
    let pack = |text: &[u8]| {
        let mut out = Vec::new();
        encode_rsyncable(&mut &*text, &mut out, 6, None, 0).unwrap();
        let mut back = Vec::new();
        let mut work = Work::default();
        decode(&mut out.as_slice(), &mut back, Format::Gzip, &mut work).unwrap();
        assert!(back == text);
        out.truncate(out.len() - 8);
        out
    };
    pack(&vec![0; 300_000]);
    pack(&[]);
    let old = pack(&text);
    text.splice(1000..1000, *b"new");
    let new = pack(&text);
    let same = old.iter().rev().zip(new.iter().rev());
    let same = same.take_while(|(a, b)| a == b).count();
    assert!(same > old.len() * 3 / 4, "{same} of {}", old.len());
}

/// A member in parts is the member of the whole, however it was cut.
#[test]
fn gzip_in_parts() {
    let text: Vec<u8> = (0..300_000u32)
        .map(|i| (i.wrapping_mul(i) % 251) as u8)
        .collect();
    for cut in [1, 7000, 65_536, 400_000] {
        let size = if cut == 1 { 100 } else { text.len() };
        for whole in [&text[..size], &[]] {
            let mut packer = GzipPacker::new(6);
            let mut packed = Vec::new();
            for part in whole.chunks(cut) {
                packed.extend(packer.pack(part, false).unwrap());
                packed.extend(packer.flush());
                assert!(packed.ends_with(&[0, 0, 0xff, 0xff]));
            }
            packed.extend(packer.pack(&[], true).unwrap());
            let mut one = GzipPacker::new(1).pack(whole, true).unwrap();
            for mut packed in [packed, std::mem::take(&mut one)] {
                let mut out = Vec::new();
                decode(
                    &mut packed.as_slice(),
                    &mut out,
                    Format::Gzip,
                    &mut Work::default(),
                )
                .unwrap();
                assert_eq!(out, whole);
                packed.clear();
            }
        }
    }
}

/// Each part comes back whole, wherever the bytes of the stream are cut, and what
/// a part has in common with the ones before it costs next to nothing.
#[test]
fn parts_of_a_stream() {
    let noise = |seed: u32, size: usize| -> Vec<u8> {
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        };
        (0..size).map(|_| next()).collect()
    };
    let random = noise(1, 70000);
    let words = |n: usize| (0..n).map(|i| (i * i % 97) as u8).collect::<Vec<_>>();
    let parts = [
        b"one".to_vec(),
        Vec::new(),
        random.clone(),
        words(150000),
        random[60000..].to_vec(),
        vec![7; 300],
    ];
    let (mut packer, mut whole) = (Packer::new(), Unpacker::new());
    let mut slow = Unpacker::new();
    for part in &parts {
        let packed = packer.pack(part).unwrap();
        assert_eq!(&whole.unpack(&packed, &mut Work::default()).unwrap(), part);
        let mut all = Vec::new();
        for piece in packed.chunks(11) {
            all.extend(slow.unpack(piece, &mut Work::default()).unwrap());
        }
        assert_eq!(&all, part);
    }
    let again = packer.pack(&vec![7; 30000]).unwrap();
    assert!(again.len() < 200);
    // A stream says no more than its part, and has a bound.
    let mut work = Work::limited(1000);
    assert!(whole.unpack(&again, &mut work).is_err());
    assert!(Unpacker::new()
        .unpack(&[0x79, 0x9c], &mut Work::default())
        .is_err());
}
