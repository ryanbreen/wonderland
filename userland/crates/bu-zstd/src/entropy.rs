//! RFC 8878 sections 4.1 and 4.2, for reading.
//!
//! Streams are read from their end. `Reverse` keeps the next bits at the top
//! of a word, so that taking some of them is one shift. The callers put
//! `MARGIN` bytes before a stream, and then a whole word can always be loaded.
use super::*;

/// Bytes that must precede every stream.
pub(super) const MARGIN: usize = 8;

fn bits(data: &[u8], p: usize, n: usize) -> Result<usize> {
    // No field is longer than 32 bits, so 8 bytes hold it at any offset.
    check(p + n <= data.len() * 8 && n <= 32)?;
    let mut bytes = [0; 8];
    let rest = &data[p / 8..];
    let len = rest.len().min(8);
    bytes[..len].copy_from_slice(&rest[..len]);
    Ok((u64::from_le_bytes(bytes) >> (p % 8) & ((1 << n) - 1)) as usize)
}

/// A stream, with the bytes before it.
#[derive(Clone, Copy)]
pub(super) struct Reverse<'a> {
    data: &'a [u8],
    /// The bits that are not taken yet, and those of the margin.
    left: usize,
    word: u64,
}
impl<'a> Reverse<'a> {
    /// The stream is all of `data` but its margin.
    pub fn new(data: &'a [u8]) -> Result<Self> {
        check(data.len() > MARGIN)?;
        let last = data[data.len() - 1];
        check(last != 0)?;
        let mut r = Self {
            data,
            left: (data.len() - 1) * 8 + last.ilog2() as usize,
            word: 0,
        };
        check(r.fill())?;
        Ok(r)
    }
    /// Load the next 57 bits or more. False means that more bits than there
    /// are were taken.
    #[inline(always)]
    pub fn fill(&mut self) -> bool {
        // A count that went below zero is a very large one here.
        let end = self.left.wrapping_add(7) / 8;
        match self.data.get(end.wrapping_sub(8)..) {
            Some([a, b, c, d, e, f, g, h, ..]) => {
                let word = u64::from_le_bytes([*a, *b, *c, *d, *e, *f, *g, *h]);
                self.word = word << (end.wrapping_mul(8).wrapping_sub(self.left) & 7);
                true
            }
            _ => false,
        }
    }
    /// The next `n` bits, up to 32, as a number.
    #[inline(always)]
    pub fn peek(&self, n: u32) -> u32 {
        (self.word >> 1).wrapping_shr(!n) as u32
    }
    #[inline(always)]
    pub fn skip(&mut self, n: u32) {
        self.word = self.word.wrapping_shl(n);
        self.left = self.left.wrapping_sub(n as usize);
    }
    #[inline(always)]
    pub fn take(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.skip(n);
        v
    }
    /// The bits that are left. Below zero, too many were taken.
    pub fn rest(&self) -> isize {
        self.left.wrapping_sub(MARGIN * 8) as isize
    }
}

/// How much of a stream is left, for a loop that takes several fields from each word it loads.
pub(super) struct Left<'a> {
    data: &'a [u8],
    /// The bits left, and those of the margin, less 57. Below zero, it is a very large number,
    /// and then there is nothing to load.
    bits: usize,
}
/// A word of a stream, whose bits below `held` are left. It has 57 of them at first, or more.
pub(super) struct Word {
    word: u64,
    held: u32,
}
impl<'a> Reverse<'a> {
    pub fn left(&self) -> Left<'a> {
        Left {
            data: self.data,
            bits: self.left.wrapping_sub(57),
        }
    }
}
impl Left<'_> {
    #[inline(always)]
    pub fn load(&self) -> Result<Word> {
        let bytes = self
            .data
            .get(self.bits / 8..)
            .and_then(|data| data.first_chunk());
        Ok(Word {
            word: u64::from_le_bytes(*bytes.ok_or_else(invalid)?),
            held: 57 + self.bits as u32 % 8,
        })
    }
    /// Note what was taken from the word that was loaded last.
    #[inline(always)]
    pub fn set(&mut self, word: &Word) {
        self.bits = (self.bits & !7)
            .wrapping_add(word.held as usize)
            .wrapping_sub(57);
    }
    pub fn is_empty(&self) -> bool {
        self.bits.wrapping_add(57) == MARGIN * 8
    }
}
impl Word {
    /// The next `n` bits, up to 32, as a number.
    #[inline(always)]
    pub fn take(&mut self, n: u32) -> u32 {
        self.held = self.held.wrapping_sub(n);
        let mask = !u64::MAX.wrapping_shl(n);
        (self.word.wrapping_shr(self.held) & mask) as u32
    }
}

impl Table {
    pub(super) fn parse(b: &mut &[u8], max_log: usize, max_sym: usize) -> Result<Self> {
        let log = bits(b, 0, 4)? + 5;
        check(log <= max_log)?;
        let mut pos = 4;
        let mut counts = [0i32; 256];
        let mut len = 0;
        let mut remaining = 1usize << log;
        while remaining != 0 {
            check(len <= max_sym)?;
            // A truncated binary code represents -1 through remaining.
            let n = (remaining + 1).ilog2() as usize;
            let cut = (2 << n) - (remaining + 2);
            let mut v = bits(b, pos, n)?;
            pos += n;
            if v >= cut {
                if bits(b, pos, 1)? != 0 {
                    v += (1 << n) - cut
                }
                pos += 1
            }
            let count = v as i32 - 1;
            remaining = remaining
                .checked_sub(count.unsigned_abs() as usize)
                .ok_or_else(invalid)?;
            counts[len] = count;
            len += 1;
            if count == 0 {
                loop {
                    let run = bits(b, pos, 2)?;
                    pos += 2;
                    len += run;
                    check(len <= max_sym)?;
                    if run < 3 {
                        break;
                    }
                }
            }
        }
        take(b, pos.div_ceil(8))?;
        Ok(Self::build(&counts[..len], log))
    }
}

/// The weights of a tree, and how many there are.
fn weights(b: &mut &[u8]) -> Result<([u8; 256], usize)> {
    let mut out = [0; 256];
    let h = num(b, 1)?;
    if h >= 128 {
        let n = h - 127;
        let pairs = take(b, n.div_ceil(2))?;
        for (two, &pair) in out.chunks_mut(2).zip(pairs) {
            two.copy_from_slice(&[pair >> 4, pair & 15]);
        }
        // An odd count leaves half a byte over.
        out[n..].fill(0);
        return Ok((out, n));
    }
    let mut stream = take(b, h)?;
    let t = Table::parse(&mut stream, 6, 11)?;
    let mut padded = [0; MARGIN + 128];
    padded[MARGIN..][..stream.len()].copy_from_slice(stream);
    let mut r = Reverse::new(&padded[..MARGIN + stream.len()])?;
    let mut states = [r.take(t.log as u32), r.take(t.log as u32)];
    check(r.rest() >= 0)?;
    let mut n = 0;
    loop {
        check(n < 254)?;
        let c = t.cells[states[0] as usize];
        out[n] = c.symbol;
        n += 1;
        if isize::from(c.bits) > r.rest() {
            out[n] = t.cells[states[1] as usize].symbol;
            return Ok((out, n + 1));
        }
        check(r.fill())?;
        states[0] = u32::from(c.base) + r.take(c.bits.into());
        states.swap(0, 1);
    }
}

/// The longest Huffman code, section 4.2.1.
const LONGEST: u32 = 11;

/// Take the symbols of five lookups from the word that a stream has loaded, which are 55 bits at
/// most, and return how many they are.
#[inline(always)]
fn five(groups: &[u32; 1 << LONGEST], r: &mut Reverse, out: &mut [u8; 19]) -> usize {
    // The lowest bit shows how many bits were taken.
    let (mut word, mut n) = (r.word | 1, 0);
    for _ in 0..5 {
        let group = groups[(word >> (64 - LONGEST)) as usize];
        // The next group goes over what is no symbol of this one.
        out[n & 15..][..4].copy_from_slice(&group.to_le_bytes());
        word = word.wrapping_shl(group >> 24);
        n += (group >> 30) as usize;
    }
    r.left = r.left.wrapping_sub(word.trailing_zeros() as usize);
    n
}

/// A Huffman code: for each value of the next 11 bits, the symbol and, from
/// bit 8, the length of its code.
#[derive(Clone, Default)]
pub(super) struct Tree {
    slots: Option<Box<[u16; 1 << LONGEST]>>,
    /// All symbols that the next 11 bits decide, up to three: the bytes, from bit 24 the length
    /// of their codes, and from bit 30 how many they are.
    groups: Option<Box<[u32; 1 << LONGEST]>>,
    /// Whether `groups` is for this code.
    grouped: bool,
    /// Whether the code is one that this frame has given.
    known: bool,
}
impl Tree {
    /// Keep the memory only.
    pub fn forget(&mut self) {
        self.known = false;
    }
    pub fn parse(b: &mut &[u8]) -> Result<Self> {
        let mut tree = Self::default();
        tree.set(b)?;
        Ok(tree)
    }
    /// The code of each byte, with its length from bit 16.
    pub fn codes(&self) -> Result<[u32; 256]> {
        let mut codes = [0; 256];
        // The last slot of a symbol is written first, and its first one last.
        for (at, slot) in self.slots()?.iter().enumerate().rev() {
            let bits = u32::from(slot >> 8);
            codes[usize::from(*slot as u8)] = at as u32 >> (LONGEST - bits) | bits << 16;
        }
        Ok(codes)
    }
    fn slots(&self) -> Result<&[u16; 1 << LONGEST]> {
        self.slots
            .as_deref()
            .filter(|_| self.known)
            .ok_or_else(invalid)
    }
    /// Read a description, section 4.2.1.
    fn set(&mut self, b: &mut &[u8]) -> Result<()> {
        let (mut w, n) = weights(b)?;
        check(w[..n].iter().all(|&v| u32::from(v) <= LONGEST))?;
        let total: usize = w[..n].iter().map(|v| (1usize << v) / 2).sum();
        check(total > 0 && total < 2048)?;
        let log = total.ilog2() + 1;
        let rest = (1usize << log) - total;
        check(rest.is_power_of_two())?;
        w[n] = rest.ilog2() as u8 + 1;
        // The two longest codes differ in their last bit alone.
        check(w[..=n].contains(&1))?;
        let slots = self
            .slots
            .get_or_insert_with(|| Box::new([0; 1 << LONGEST]));
        // Where the codes of each weight start. They rise with the weight, and
        // then with the symbol.
        let mut next = [0usize; 14];
        for &weight in &w[..=n] {
            let weight = usize::from(weight);
            next[weight + 1] += ((1 << weight) / 2) << (LONGEST - log);
        }
        for weight in 1..next.len() {
            next[weight] += next[weight - 1];
        }
        check(next[13] == slots.len())?;
        for (symbol, &weight) in w[..=n].iter().enumerate().filter(|(_, &w)| w != 0) {
            let size = 1 << (u32::from(weight) - 1 + LONGEST - log);
            let at = &mut next[usize::from(weight)];
            let slot = symbol as u16 | (log as u16 + 1 - u16::from(weight)) << 8;
            slots[*at..][..size].fill(slot);
            *at += size;
        }
        self.known = true;
        self.grouped = false;
        Ok(())
    }
    /// Make `groups` for this code.
    fn group(&mut self) -> Result<()> {
        if std::mem::replace(&mut self.grouped, true) {
            return Ok(());
        }
        let mut groups = self
            .groups
            .take()
            .unwrap_or_else(|| Box::new([0; 1 << LONGEST]));
        let slots = self.slots()?;
        for (at, group) in groups.iter_mut().enumerate() {
            let (mut bits, mut n) = (0, 0);
            *group = 0;
            while n < 3 {
                let slot = slots[(at << bits) & (slots.len() - 1)];
                let more = bits + u32::from(slot >> 8);
                if more > LONGEST {
                    break;
                }
                *group |= u32::from(slot as u8) << (8 * n);
                bits = more;
                n += 1;
            }
            *group |= bits << 24 | n << 30;
        }
        self.groups = Some(groups);
        Ok(())
    }

    /// Decode the last symbols of a stream, or all of a short one.
    fn finish(&self, r: &mut Reverse, out: &mut [u8]) -> Result<()> {
        let slots = self.slots()?;
        for byte in out {
            check(r.fill())?;
            let slot = slots[r.peek(LONGEST) as usize];
            r.skip(u32::from(slot >> 8));
            *byte = slot as u8;
        }
        check(r.rest() == 0)
    }

    /// Decode four streams side by side. Each gives five symbols, of at most
    /// 55 bits, for each word it loads.
    #[inline(always)]
    fn four(&self, r: &mut [Reverse; 4], out: [&mut [u8]; 4]) -> Result<()> {
        const STEP: usize = 5;
        let slots = self.slots()?;
        let [a, b, c, d] = out;
        let steps = d.len() / STEP;
        let (a, a_end) = a.split_at_mut(steps * STEP);
        let (b, b_end) = b.split_at_mut(steps * STEP);
        let (c, c_end) = c.split_at_mut(steps * STEP);
        let (d, d_end) = d.split_at_mut(steps * STEP);
        let [ra, rb, rc, rd] = r;
        let rows = (a.as_chunks_mut::<STEP>().0.iter_mut())
            .zip(b.as_chunks_mut::<STEP>().0)
            .zip(c.as_chunks_mut::<STEP>().0)
            .zip(d.as_chunks_mut::<STEP>().0);
        // The lowest bit of each word is set. Later it shows how many bits were
        // taken, which saves counting them.
        for (((a, b), c), d) in rows {
            check(ra.fill() & rb.fill() & rc.fill() & rd.fill())?;
            let (mut w, mut x, mut y, mut z) = (ra.word | 1, rb.word | 1, rc.word | 1, rd.word | 1);
            let next = |word: &mut u64, out: &mut u8| {
                let slot = slots[(*word >> (64 - LONGEST)) as usize];
                *word = word.wrapping_shl((slot >> 8).into());
                *out = slot as u8;
            };
            for (((a, b), c), d) in a.iter_mut().zip(b).zip(c).zip(d) {
                next(&mut w, a);
                next(&mut x, b);
                next(&mut y, c);
                next(&mut z, d);
            }
            ra.left = ra.left.wrapping_sub(w.trailing_zeros() as usize);
            rb.left = rb.left.wrapping_sub(x.trailing_zeros() as usize);
            rc.left = rc.left.wrapping_sub(y.trailing_zeros() as usize);
            rd.left = rd.left.wrapping_sub(z.trailing_zeros() as usize);
        }
        for (r, out) in r.iter_mut().zip([a_end, b_end, c_end, d_end]) {
            self.finish(r, out)?;
        }
        Ok(())
    }

    /// Decode four streams of short codes, of which most lookups give several symbols.
    #[inline(always)]
    fn four_short(&self, r: &mut [Reverse; 4], out: [&mut [u8]; 4]) -> Result<()> {
        let groups = self.groups.as_deref().ok_or_else(invalid)?;
        let [a, b, c, d] = out;
        let [ra, rb, rc, rd] = r;
        let mut at = [0; 4];
        while let (Some(a), Some(b), Some(c), Some(d)) = (
            a[at[0]..].first_chunk_mut(),
            b[at[1]..].first_chunk_mut(),
            c[at[2]..].first_chunk_mut(),
            d[at[3]..].first_chunk_mut(),
        ) {
            check(ra.fill() & rb.fill() & rc.fill() & rd.fill())?;
            // One stream after the other needs few registers, and the processor still overlaps them.
            at[0] += five(groups, ra, a);
            at[1] += five(groups, rb, b);
            at[2] += five(groups, rc, c);
            at[3] += five(groups, rd, d);
        }
        for ((r, out), mut at) in r.iter_mut().zip([a, b, c, d]).zip(at) {
            while let Some(room) = out[at..].first_chunk_mut() {
                check(r.fill())?;
                at += five(groups, r, room);
            }
            self.finish(r, &mut out[at..])?;
        }
        Ok(())
    }

    /// Read the literals of a block, at most `max`, into the start of `out`,
    /// and return how many there are. `b` is what is left of `block`, which
    /// starts with a margin.
    pub fn literals(
        &mut self,
        block: &[u8],
        b: &mut &[u8],
        max: usize,
        out: &mut [u8],
    ) -> Result<usize> {
        let first = *b.first().ok_or_else(invalid)?;
        let kind = first & 3;
        let fmt = (first >> 2) & 3;
        if kind < 2 {
            let n = match fmt {
                1 => num(b, 2)? >> 4,
                3 => num(b, 3)? >> 4,
                _ => num(b, 1)? >> 3,
            };
            check(n <= max)?;
            if kind == 0 {
                out[..n].copy_from_slice(take(b, n)?);
            } else {
                out[..n].fill(num(b, 1)? as u8);
            }
            return Ok(n);
        }
        let size = usize::from(fmt.max(1)) + 2;
        let width = size * 4 - 2;
        let header = num(b, size)? >> 4;
        let n = header & ((1 << width) - 1);
        check(n <= max)?;
        let mut data = take(b, header >> width)?;
        if kind == 2 {
            self.set(&mut data)?
        }
        // The headers before a stream are longer than nothing, but can be
        // shorter than a margin. The one of the block makes up for that.
        let end = block.len() - b.len();
        let stream = |after: usize, len: usize| {
            Reverse::new(&block[end - after - len - MARGIN..end - after])
        };
        let out = &mut out[..n];
        if fmt == 0 {
            self.finish(&mut stream(0, data.len())?, out)?;
            return Ok(n);
        }
        // The table of groups takes a while to make.
        let short = n >= 4096 && data.len() * 8 < 5 * n;
        if short {
            self.group()?;
        }
        let sizes = [num(&mut data, 2)?, num(&mut data, 2)?, num(&mut data, 2)?];
        let chunk = n.div_ceil(4);
        check(3 * chunk <= n)?;
        let mut after = data.len();
        let mut next = |len: usize| {
            after = after.checked_sub(len).ok_or_else(invalid)?;
            stream(after, len)
        };
        let (a, b, c) = (next(sizes[0])?, next(sizes[1])?, next(sizes[2])?);
        let d = stream(0, after)?;
        let (one, rest) = out.split_at_mut(chunk);
        let (two, rest) = rest.split_at_mut(chunk);
        let (three, four) = rest.split_at_mut(chunk);
        let (mut streams, out) = ([a, b, c, d], [one, two, three, four]);
        bu_sys::newer(|| {
            if short {
                self.four_short(&mut streams, out)
            } else {
                self.four(&mut streams, out)
            }
        })?;
        Ok(n)
    }
}
