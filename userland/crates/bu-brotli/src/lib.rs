//! A decoder for the compressed data format of RFC 7932, from that text alone.
//! The window is what the stream asks for, which is 16 MiB at most, and memory
//! grows only with what comes out, up to twice that.
#![forbid(unsafe_code)]
mod bits;
mod tables;
#[cfg(test)]
mod tests;

use bits::{Bits, Codes};
use std::io::{Error, ErrorKind, Read, Result, Write};
use tables::{Change, DEPTHS, LUT0, LUT1, LUT2, TRANSFORMS, WORDS};

fn broken() -> Error {
    Error::new(ErrorKind::InvalidData, "invalid brotli stream")
}
fn check(right: bool) -> Result<()> {
    right.then_some(()).ok_or_else(broken)
}

/// Decode one stream, and tell whether the input ends with it. An input that ends
/// before the stream gives `UnexpectedEof`.
pub fn decode(input: impl Read, out: impl Write) -> Result<bool> {
    let mut stream = Stream::open(input, out)?;
    while !stream.block()? {}
    stream.bits.align()?;
    stream.output.send()?;
    stream.output.out.flush()?;
    Ok(stream.bits.bytes(&mut [0])? == 0)
}

/// How much goes out at once.
const PART: usize = 1 << 16;
struct Output<W> {
    out: W,
    /// The window, and what came after it.
    data: Vec<u8>,
    /// How much of the data went out.
    sent: usize,
    window: usize,
    /// All that the stream had, but no more than the window.
    total: usize,
}
impl<W: Write> Output<W> {
    /// Send what waits, and forget what the window has no room for, once that is
    /// as much as the window.
    fn send(&mut self) -> Result<()> {
        self.out.write_all(&self.data[self.sent..])?;
        if self.data.len() >= 2 * self.window.max(PART) {
            self.data.drain(..self.data.len() - self.window);
        }
        self.sent = self.data.len();
        Ok(())
    }
    /// After `n` more bytes, send what waits if that is much.
    fn grown(&mut self, n: usize) -> Result<()> {
        self.total = self.window.min(self.total + n);
        if self.data.len() - self.sent >= PART {
            self.send()?;
        }
        Ok(())
    }
    /// The last byte, and the one before it.
    fn last(&self) -> [u8; 2] {
        match self.data[..] {
            [.., b, a] => [a, b],
            [a] => [a, 0],
            [] => [0, 0],
        }
    }
    /// Repeat what is so far back.
    fn copy(&mut self, distance: usize, mut size: usize) -> Result<()> {
        while size > 0 {
            let from = self.data.len() - distance;
            let n = size.min(distance).min(PART);
            self.data.extend_from_within(from..from + n);
            size -= n;
            self.grown(n)?;
        }
        Ok(())
    }
}

/// The blocks of one of the three categories (section 6).
#[derive(Default)]
struct Blocks {
    /// How many types there are.
    types: usize,
    kind: usize,
    before: usize,
    /// How many elements this block still has.
    left: usize,
    /// The codes for types and for counts.
    codes: Codes,
}
/// The extra bits of the codes for counts, insert lengths, and copy lengths, and
/// the lowest number that each stands for.
const COUNTS: [(u8, usize); 26] = ranges(
    [
        2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 7, 8, 9, 10, 11, 12, 13, 24,
    ],
    1,
);
const INSERTS: [(u8, usize); 24] = ranges(
    [
        0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 12, 14, 24,
    ],
    0,
);
const COPIES: [(u8, usize); 24] = ranges(
    [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 24,
    ],
    2,
);
const fn ranges<const N: usize>(bits: [u8; N], first: usize) -> [(u8, usize); N] {
    let mut out = [(0, first); N];
    let mut i = 0;
    while i < N {
        out[i].0 = bits[i];
        if i > 0 {
            out[i].1 = out[i - 1].1 + (1 << bits[i - 1]);
        }
        i += 1;
    }
    out
}
/// The insert and the copy length codes that each 64 of the combined ones start
/// with (section 5).
const CELLS: [(usize, usize); 11] = [
    (0, 0),
    (0, 8),
    (0, 0),
    (0, 8),
    (8, 0),
    (8, 8),
    (0, 16),
    (16, 0),
    (8, 16),
    (16, 8),
    (16, 16),
];

/// The four context modes of section 7.1, each as what the last byte gives, and
/// then what the one before it gives.
static MODES: [[u8; 512]; 4] = {
    let mut modes = [[0; 512]; 4];
    let mut i = 0;
    while i < 256 {
        modes[0][i] = i as u8 & 63;
        modes[1][i] = i as u8 >> 2;
        modes[2][i] = LUT0[i];
        modes[2][256 + i] = LUT1[i];
        modes[3][i] = LUT2[i] << 3;
        modes[3][256 + i] = LUT2[i];
        i += 1;
    }
    modes
};

struct Stream<R, W> {
    bits: Bits<R>,
    output: Output<W>,
    /// The last four, the latest first.
    distances: [usize; 4],
}
impl<R: Read, W: Write> Stream<R, W> {
    /// Read the size of the window (section 9.1).
    fn open(input: R, out: W) -> Result<Self> {
        let mut bits = Bits::new(input);
        let window = match bits.flag()? {
            false => 16,
            true => match bits.take(3)? {
                0 => match bits.take(3)? {
                    0 => 17,
                    1 => return Err(broken()),
                    n => 8 + n,
                },
                n => 17 + n,
            },
        };
        Ok(Self {
            bits,
            output: Output {
                out,
                data: Vec::new(),
                sent: 0,
                window: (1 << window) - 16,
                total: 0,
            },
            distances: [4, 11, 15, 16],
        })
    }
    /// Read a meta-block (section 9.2), and tell whether it is the last one.
    fn block(&mut self) -> Result<bool> {
        let bits = &mut self.bits;
        let last = bits.flag()?;
        if last && bits.flag()? {
            return Ok(true);
        }
        let digits = 4 + bits.take(2)? as u32;
        if digits == 7 {
            check(!bits.flag()?)?;
            let bytes = bits.take(2)? as u32;
            let mut size = 0;
            if bytes > 0 {
                size = bits.take(8 * bytes)?;
                check(bytes == 1 || size >> (8 * (bytes - 1)) > 0)?;
                size += 1;
            }
            bits.align()?;
            self.stored(size, |_, _| Ok(()))?;
            return Ok(last);
        }
        let size = bits.take(4 * digits)?;
        check(digits == 4 || size >> (4 * (digits - 1)) > 0)?;
        let size = size + 1;
        if !last && bits.flag()? {
            bits.align()?;
            self.stored(size, |output, part| {
                output.data.extend(part);
                output.grown(part.len())
            })?;
            return Ok(false);
        }
        self.commands(size)?;
        Ok(last)
    }
    /// Read whole bytes.
    fn stored(
        &mut self,
        mut size: usize,
        mut each: impl FnMut(&mut Output<W>, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut part = [0; 4096];
        while size > 0 {
            let most = size.min(part.len());
            let n = self.bits.bytes(&mut part[..most])?;
            if n == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            each(&mut self.output, &part[..n])?;
            size -= n;
        }
        Ok(())
    }
    /// A number from 1 to 256.
    fn count(&mut self) -> Result<usize> {
        if !self.bits.flag()? {
            return Ok(1);
        }
        let n = self.bits.take(3)?;
        Ok((1 << n) + 1 + self.bits.take(n as u32)?)
    }
    fn blocks(&mut self) -> Result<Blocks> {
        let mut blocks = Blocks {
            types: self.count()?,
            before: 1,
            // More than any meta-block takes.
            left: 1 << 25,
            ..Blocks::default()
        };
        if blocks.types > 1 {
            self.bits.code(blocks.types + 2, &mut blocks.codes)?;
            self.bits.code(26, &mut blocks.codes)?;
            self.size(&mut blocks)?;
        }
        Ok(blocks)
    }
    fn size(&mut self, blocks: &mut Blocks) -> Result<()> {
        let (width, least) = COUNTS[self.bits.symbol(&blocks.codes, 1)?];
        blocks.left = least + self.bits.take(u32::from(width))?;
        Ok(())
    }
    /// Start another block when this one is over.
    #[inline(always)]
    fn turn(&mut self, blocks: &mut Blocks) -> Result<()> {
        if blocks.left > 0 {
            return Ok(());
        }
        check(blocks.types > 1)?;
        let next = match self.bits.symbol(&blocks.codes, 0)? {
            0 => blocks.before,
            1 => (blocks.kind + 1) % blocks.types,
            n => n - 2,
        };
        blocks.before = blocks.kind;
        blocks.kind = next;
        self.size(blocks)
    }
    /// A context map of this size, and the number of codes that it names
    /// (section 7.3).
    fn map(&mut self, size: usize) -> Result<(Vec<u8>, usize)> {
        let trees = self.count()?;
        let mut map = vec![0; size];
        if trees == 1 {
            return Ok((map, trees));
        }
        let runs = match self.bits.flag()? {
            false => 0,
            true => self.bits.take(4)? + 1,
        };
        let mut codes = Codes::default();
        self.bits.code(trees + runs, &mut codes)?;
        let mut at = 0;
        while at < size {
            match self.bits.symbol(&codes, 0)? {
                0 => at += 1,
                n if n <= runs => {
                    at += (1 << n) + self.bits.take(n as u32)?;
                    check(at <= size)?;
                }
                n => {
                    map[at] = (n - runs) as u8;
                    at += 1;
                }
            }
        }
        if self.bits.flag()? {
            // Move what is named to the front.
            let mut order: [u8; 256] = std::array::from_fn(|i| i as u8);
            for value in &mut map {
                let index = usize::from(*value);
                *value = order[index];
                order[..=index].rotate_right(1);
            }
        }
        Ok((map, trees))
    }
    fn codes(&mut self, count: usize, size: usize) -> Result<Codes> {
        let mut codes = Codes::default();
        for _ in 0..count {
            self.bits.code(size, &mut codes)?;
        }
        Ok(codes)
    }

    /// The rest of the header, and the data (sections 9.2 and 9.3).
    fn commands(&mut self, mut left: usize) -> Result<()> {
        let mut literals = self.blocks()?;
        let mut lengths = self.blocks()?;
        let mut places = self.blocks()?;
        let postfix = self.bits.take(2)? as u32;
        let direct = self.bits.take(4)? << postfix;
        let modes = (0..literals.types).map(|_| self.bits.take(2));
        let modes = modes.collect::<Result<Vec<_>>>()?;
        let (literal_map, literal_trees) = self.map(64 * literals.types)?;
        let (place_map, place_trees) = self.map(4 * places.types)?;
        let literal_codes = self.codes(literal_trees, 256)?;
        let length_codes = self.codes(lengths.types, 704)?;
        let place_codes = self.codes(place_trees, 16 + direct + (48 << postfix))?;
        loop {
            if self.bits.dry() {
                // Nothing that is done waits for what is not here yet.
                self.output.send()?;
            }
            self.turn(&mut lengths)?;
            lengths.left -= 1;
            let symbol = self.bits.symbol(&length_codes, lengths.kind)?;
            let (insert, copy) = CELLS[symbol / 64];
            let (width, least) = INSERTS[insert + (symbol >> 3 & 7)];
            let mut insert = least + self.bits.take(u32::from(width))?;
            let (width, least) = COPIES[copy + (symbol & 7)];
            let copy = least + self.bits.take(u32::from(width))?;

            left = left.checked_sub(insert).ok_or_else(broken)?;
            let [mut a, mut b] = self.output.last();
            while insert > 0 {
                self.turn(&mut literals)?;
                let run = insert.min(literals.left).min(PART);
                let mode = &MODES[modes[literals.kind]];
                let map = literal_map[64 * literals.kind..].first_chunk::<64>();
                let map = map.ok_or_else(broken)?;
                for _ in 0..run {
                    let context = mode[usize::from(a)] | mode[256 + usize::from(b)];
                    let which = map[usize::from(context & 63)];
                    let symbol = self.bits.symbol(&literal_codes, usize::from(which))?;
                    (a, b) = (symbol as u8, a);
                    self.output.data.push(a);
                }
                insert -= run;
                literals.left -= run;
                self.output.grown(run)?;
            }
            if left == 0 {
                return Ok(());
            }

            let mut code = 0;
            if symbol >= 128 {
                self.turn(&mut places)?;
                places.left -= 1;
                let which = place_map[4 * places.kind + copy.min(5) - 2];
                code = self.bits.symbol(&place_codes, usize::from(which))?;
            }
            let distance = self.distance(code, direct, postfix)?;
            let most = self.output.total;
            if distance <= most {
                if code > 0 {
                    self.distances.rotate_right(1);
                    self.distances[0] = distance;
                }
                left = left.checked_sub(copy).ok_or_else(broken)?;
                self.output.copy(distance, copy)?;
            } else {
                let word = word(copy, distance - most - 1).ok_or_else(broken)?;
                left = left.checked_sub(word.len()).ok_or_else(broken)?;
                self.output.data.extend(&word);
                self.output.grown(word.len())?;
            }
            if left == 0 {
                return Ok(());
            }
        }
    }
    /// The distance of a code (section 4).
    #[inline(always)]
    fn distance(&mut self, code: usize, direct: usize, postfix: u32) -> Result<usize> {
        if let Some(rest) = code.checked_sub(16 + direct) {
            let width = 1 + (rest >> (postfix + 1)) as u32;
            let high = rest >> postfix;
            let low = rest & ((1 << postfix) - 1);
            let offset = ((2 + (high & 1)) << width) - 4;
            let extra = self.bits.take(width)?;
            return Ok(((offset + extra) << postfix) + low + direct + 1);
        }
        let near = |i: usize| self.distances[i];
        Ok(match code {
            0..4 => near(code),
            4..16 => {
                // One less, one more, two less, and so on.
                let from = near(usize::from(code >= 10));
                let step = (code - 4) % 6 / 2 + 1;
                match code % 2 {
                    0 => from
                        .checked_sub(step)
                        .filter(|n| *n > 0)
                        .ok_or_else(broken)?,
                    _ => from + step,
                }
            }
            _ => code - 15,
        })
    }
}

/// A word of the dictionary in one of its forms (section 8).
fn word(size: usize, number: usize) -> Option<Vec<u8>> {
    let depth = *DEPTHS.get(size).filter(|depth| **depth > 0)?;
    let (before, change, after) = *TRANSFORMS.get(number >> depth)?;
    let words = |size: usize| size << DEPTHS[size];
    let start = (4..size).map(words).sum::<usize>() + size * (number & ((1 << depth) - 1));
    let mut word = WORDS[start..start + size].to_vec();
    let cut = |n: u8| usize::from(n).min(size);
    match change {
        Change::Whole => {}
        Change::First => {
            ferment(&mut word);
        }
        Change::All => {
            let mut at = 0;
            while at < size {
                at += ferment(&mut word[at..]);
            }
        }
        Change::Front(n) => drop(word.drain(..cut(n))),
        Change::Back(n) => word.truncate(size - cut(n)),
    }
    Some([before, &word, after].concat())
}
/// Turn the first character into a capital, as far as that is a matter of one bit
/// or two in it, and tell its size.
fn ferment(word: &mut [u8]) -> usize {
    let (size, at, bits) = match word[0] {
        first @ 0..192 => (1, 0, if first.is_ascii_lowercase() { 32 } else { 0 }),
        192..224 => (2, 1, 32),
        _ => (3, 2, 5),
    };
    if let Some(byte) = word.get_mut(at) {
        *byte ^= bits;
    }
    size
}
