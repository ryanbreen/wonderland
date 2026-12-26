use super::*;
use crate::entropy::{Reverse, Tree, MARGIN};
use std::cell::Cell as Slot;

/// One state of a table for literal lengths, offsets, or match lengths: what
/// its code stands for, and where the next state comes from. It is one word,
/// so that one load brings all of it.
#[derive(Clone, Copy, Default)]
struct Step(u64);
impl Step {
    fn new(base: u32, extra: u8, next: u16, bits: u8) -> Self {
        let high = u32::from(next) | u32::from(extra) << 16 | u32::from(bits) << 24;
        Self(u64::from(base) | u64::from(high) << 32)
    }
    fn base(self) -> u32 {
        self.0 as u32
    }
    /// Bits to add to `base`.
    fn extra(self) -> u32 {
        (self.0 >> 48) as u8 as u32
    }
    fn next(self) -> u32 {
        (self.0 >> 32) as u16 as u32
    }
    /// Bits to add to `next`.
    fn bits(self) -> u32 {
        (self.0 >> 56) as u32
    }
}

/// Such a table. The largest one has 2^9 states.
#[derive(Clone)]
pub(super) struct Steps {
    log: u32,
    list: Box<[Step; 512]>,
}
/// For each code its smallest value, and how many bits are added to that.
const CODES: [[(u32, u8); 64]; 3] = {
    let mut out = [[(0, 0); 64]; 3];
    let mut code = 0;
    while code < 64 {
        if code < LL.len() - 1 {
            out[0][code] = (LL[code] as u32, width(LL, code) as u8);
        }
        if code < 32 {
            out[1][code] = (1 << code, code as u8);
        }
        if code < ML.len() - 1 {
            out[2][code] = (ML[code] as u32, width(ML, code) as u8);
        }
        code += 1;
    }
    out
};
impl Default for Steps {
    fn default() -> Self {
        Self {
            log: 0,
            list: Box::new([Step::default(); 512]),
        }
    }
}
impl Steps {
    pub fn new(table: &Table, kind: usize) -> Self {
        let mut steps = Self::default();
        steps.set(table, kind);
        steps
    }
    fn set(&mut self, table: &Table, kind: usize) {
        let codes = &CODES[kind];
        for (step, cell) in self.list.iter_mut().zip(table.cells()) {
            let (base, extra) = codes[usize::from(cell.symbol) & 63];
            *step = Step::new(base, extra, cell.base, cell.bits);
        }
        self.log = table.log as u32;
    }
    fn copy(&mut self, from: &Self) {
        self.log = from.log;
        let n = 1 << self.log;
        self.list[..n].copy_from_slice(&from.list[..n]);
    }
}
/// The three tables that a block can name by a number.
static PREDEFINED: std::sync::LazyLock<[Steps; 3]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|kind| {
        let (counts, log) = Table::standard(kind);
        Steps::new(&Table::build(counts, log), kind)
    })
});

/// What a frame needs and the next one can use again.
#[derive(Default)]
struct Memory {
    /// The window, and what follows it. Copies may write past the end of the
    /// data, up to `SPARE` bytes.
    history: Vec<u8>,
    literals: Vec<u8>,
    /// A compressed block, behind a margin.
    block: Vec<u8>,
    tables: [Steps; 3],
    tree: Tree,
    /// Input that was read ahead.
    input: Vec<u8>,
}
thread_local! {
    /// Many small files would spend most of their time on new memory.
    static KEPT: Slot<Option<Box<Memory>>> = const { Slot::new(None) };
}

struct Frame {
    memory: Box<Memory>,
    /// Which of the tables are set.
    known: [bool; 3],
    offsets: [u32; 3],
    window: usize,
    /// The largest block.
    max: usize,
    /// The end of the data in the history.
    at: usize,
    /// Once the history is full, the data go on at its start. This is where those before that
    /// end, or zero.
    old: usize,
    /// Bytes of the frame before the current block.
    total: u64,
    /// What the header says about the size.
    expected: Option<u64>,
    /// Whether a checksum follows, and what it is so far if that matters.
    summed: bool,
    hash: Option<Hash>,
}

/// What a decoder may use.
pub struct Limits<'a> {
    pub window: u64,
    pub dictionary: Option<&'a Dictionary>,
    /// Compare each frame's checksum, when it has one.
    pub check: bool,
}
impl Default for Limits<'_> {
    fn default() -> Self {
        Self {
            window: 128 << 20,
            dictionary: None,
            check: true,
        }
    }
}

/// Copies move this many bytes at a time, and can write as many too much.
const CHUNK: usize = 32;
const SPARE: usize = 2 * CHUNK;

#[inline(always)]
fn chunk(buf: &mut [u8], from: usize, to: usize) {
    let bytes: [u8; CHUNK] = *buf[from..].first_chunk().unwrap();
    *buf[to..].first_chunk_mut().unwrap() = bytes;
}

/// Repeat `len` bytes from `dist` before `at`, which the caller has checked.
#[inline(always)]
fn repeat(buf: &mut [u8], at: usize, dist: usize, len: usize) {
    // A chunk is read before it is written, so it is right as far as `dist`.
    let from = at.wrapping_sub(dist);
    chunk(buf, from, at);
    if len > dist.min(CHUNK) {
        if dist >= CHUNK && len <= 2 * CHUNK {
            chunk(buf, from + CHUNK, at + CHUNK);
        } else {
            repeat_long(buf, at, dist, len);
        }
    }
}
fn repeat_long(buf: &mut [u8], at: usize, dist: usize, len: usize) {
    if dist == 1 {
        let byte = buf[at - 1];
        buf[at..at + len].fill(byte);
        return;
    }
    if dist >= len {
        buf.copy_within(at - dist..at - dist + len, at);
        return;
    }
    // Double the distance until a whole chunk fits into it.
    let (mut to, mut gap) = (at, dist);
    while gap < CHUNK {
        chunk(buf, at - dist, to);
        to += gap;
        gap *= 2;
    }
    while to < at + len {
        chunk(buf, to - gap, to);
        to += CHUNK;
    }
}

/// Repeat what starts at `from`, before the end of the last round through the history, and goes
/// on at its start.
#[inline(never)]
fn repeat_old(buf: &mut [u8], from: usize, at: usize, dist: usize, len: usize) {
    let back = dist - at;
    if len <= back.min(CHUNK) {
        chunk(buf, from, at);
        return;
    }
    let n = len.min(back);
    buf.copy_within(from..from + n, at);
    if n < len {
        repeat(buf, at + n, dist, len - n);
    }
}

/// Where the sequences of a block read from and write to.
struct Spans<'a> {
    literals: &'a [u8],
    /// How many literals there are.
    count: usize,
    history: &'a mut [u8],
    at: usize,
    /// The end of the largest block.
    end: usize,
    window: usize,
    /// Everything before this index is still in the window, a dictionary too.
    open: usize,
    /// Where the data end that precede those at the start of the history, or zero.
    old: usize,
}
impl Spans<'_> {
    /// Run `n` sequences, and return how many literals they used.
    #[inline(always)]
    fn run(
        &mut self,
        bits: &Reverse,
        n: usize,
        tables: [&Steps; 3],
        offsets: &mut [u32; 3],
    ) -> Result<usize> {
        // Copies of this function's own can stay in registers.
        let mut bits = *bits;
        let [lls, ofs, mls] = tables.map(|t| &*t.list);
        let [mut ll, mut of, mut ml] = [0, 1, 2].map(|i| bits.take(tables[i].log));
        let [mut one, mut two, mut three] = *offsets;
        let (mut at, end, window, open) = (self.at, self.end, self.window, self.open);
        let old = self.old;
        let history = &mut *self.history;
        let mut literals = self.literals;
        let mut left = bits.left();
        for more in (0..n).rev() {
            let l = lls[ll as usize & 511];
            let o = ofs[of as usize & 511];
            let m = mls[ml as usize & 511];
            let mut word = left.load()?;
            let value = o.base().wrapping_add(word.take(o.extra()));
            // The states take 26 bits at most, and a word has 57 or more.
            let much = l.extra().wrapping_add(o.extra()).wrapping_add(m.extra()) > 31;
            if much {
                left.set(&word);
                word = left.load()?;
            }
            let len = m.base().wrapping_add(word.take(m.extra())) as usize;
            let run = l.base().wrapping_add(word.take(l.extra())) as usize;
            if more != 0 {
                if much {
                    left.set(&word);
                    word = left.load()?;
                }
                ll = l.next().wrapping_add(word.take(l.bits()));
                ml = m.next().wrapping_add(word.take(m.bits()));
                of = o.next().wrapping_add(word.take(o.bits()));
            }
            left.set(&word);
            // Section 3.1.1.5: small values name one of the last offsets. Which
            // it will be is hard to foresee, so nothing here is a branch.
            let place = value.wrapping_add(u32::from(run == 0));
            let named = [one, one, two, three][place as usize & 3];
            let named = if place > 3 {
                one.wrapping_sub(1)
            } else {
                named
            };
            let new = value > 3;
            let next = if new { value.wrapping_sub(3) } else { named };
            three = if new || place > 2 { two } else { three };
            two = if new || place > 1 { one } else { two };
            one = next;
            let dist = next as usize;
            let start = at.wrapping_add(run);
            let stop = start.wrapping_add(len);
            check(stop <= end)?;
            // Section 3.1.1.1.3: a dictionary stays within reach until the
            // frame's own data fill the window.
            let near = dist.wrapping_sub(1) < start && (dist <= window || start <= open);
            let back = dist.wrapping_sub(start);
            check(near || back.wrapping_sub(1) < old && dist <= window)?;
            let bytes: [u8; CHUNK] = *literals.first_chunk().ok_or_else(invalid)?;
            *history[at..].first_chunk_mut().unwrap() = bytes;
            let (head, rest) = literals.split_at_checked(run).ok_or_else(invalid)?;
            literals = rest;
            if run > CHUNK {
                history[at..start].copy_from_slice(head);
            }
            if near {
                repeat(history, start, dist, len);
            } else {
                repeat_old(history, old - back, start, dist, len);
            }
            at = stop;
        }
        check(left.is_empty())?;
        *offsets = [one, two, three];
        self.at = at;
        let used = self.literals.len() - literals.len();
        check(used <= self.count)?;
        Ok(used)
    }
}

impl Frame {
    /// Decode the compressed block in memory.
    fn block(&mut self) -> Result<()> {
        let max = self.max;
        let Memory {
            history,
            literals,
            block,
            tables,
            tree,
            ..
        } = &mut *self.memory;
        let mut b = &block[MARGIN..];
        let count = tree.literals(block, &mut b, max, literals)?;
        let h = num(&mut b, 1)?;
        let n = match h {
            0 => {
                check(b.is_empty())?;
                history[self.at..][..count].copy_from_slice(&literals[..count]);
                self.at += count;
                return Ok(());
            }
            1..=127 => h,
            255 => num(&mut b, 2)? + 0x7f00,
            _ => ((h - 128) << 8) + num(&mut b, 1)?,
        };
        check(n <= max / 3)?;
        let modes = num(&mut b, 1)?;
        check(modes & 3 == 0)?;
        for (i, (t, known)) in tables.iter_mut().zip(&mut self.known).enumerate() {
            let limit = [35, 31, 52][i];
            match (modes >> (6 - i * 2)) & 3 {
                0 => t.copy(&PREDEFINED[i]),
                1 => {
                    let symbol = num(&mut b, 1)?;
                    check(symbol <= limit)?;
                    let mut counts = [0; 64];
                    counts[symbol] = 1;
                    t.set(&Table::build(&counts, 0), i);
                }
                2 => t.set(&Table::parse(&mut b, if i == 1 { 8 } else { 9 }, limit)?, i),
                _ => check(*known)?,
            }
            *known = true;
        }
        let bits = Reverse::new(&block[block.len() - b.len() - MARGIN..])?;
        // The bytes that may still come before the window has passed the start.
        let open = (self.window as u64).saturating_sub(self.total);
        let mut spans = Spans {
            literals,
            count,
            history: &mut history[..],
            at: self.at,
            end: self.at + max,
            window: self.window,
            open: self
                .at
                .saturating_add(usize::try_from(open).unwrap_or(usize::MAX)),
            old: self.old,
        };
        let [ll, of, ml] = &*tables;
        let used = bu_sys::newer(|| spans.run(&bits, n, [ll, of, ml], &mut self.offsets))?;
        let at = spans.at;
        let end = spans.end;
        let rest = &literals[used..count];
        check(at + rest.len() <= end)?;
        history[at..][..rest.len()].copy_from_slice(rest);
        self.at = at + rest.len();
        Ok(())
    }

    /// Make room for one more block: go on over what is before the window, or
    /// grow. `most` is all that the frame can still bring.
    fn room(&mut self, most: u64) {
        let history = &mut self.memory.history;
        let need = self.at + self.max + SPARE;
        if need <= history.len() {
            return;
        }
        // The block must not reach the part of the window that follows it.
        let least = self.window + self.max + SPARE;
        if self.total > self.window as u64 && self.at >= least {
            self.old = self.at;
            self.at = 0;
            return;
        }
        // Grow with the data, as a header can promise more than there is.
        let full = least + self.max + SPARE;
        let all = usize::try_from(most).unwrap_or(usize::MAX);
        let all = all.saturating_add(need);
        let size = match history.len() / BLOCK {
            0..8 => 8 * BLOCK,
            8..128 => 128 * BLOCK,
            n => 2 * n * BLOCK,
        };
        // New memory is zero without being written.
        let mut new = vec![0; size.min(full).min(all).max(need)];
        new[..self.at].copy_from_slice(&history[..self.at]);
        *history = new;
    }

    /// Decode what follows the header.
    fn blocks(&mut self, r: &mut Input, out: &mut dyn Write) -> Result<()> {
        let last = loop {
            let header = read(r, 3)? as usize;
            let n = header >> 3;
            check(n <= self.max)?;
            // A last block is no larger than it says, or than what is missing.
            let most = self
                .expected
                .map_or(u64::MAX, |n| n.saturating_sub(self.total));
            self.room(most.max(n as u64));
            let start = self.at;
            let memory = &mut *self.memory;
            match (header >> 1) & 3 {
                0 => {
                    fill(r, &mut memory.history[start..start + n])?;
                    self.at += n;
                }
                1 => {
                    let byte = read(r, 1)? as u8;
                    memory.history[start..start + n].fill(byte);
                    self.at += n;
                }
                2 => {
                    memory.block.resize(MARGIN + n, 0);
                    fill(r, &mut memory.block[MARGIN..])?;
                    self.block()?
                }
                _ => return Err(invalid()),
            }
            let chunk = &self.memory.history[start..self.at];
            self.total += chunk.len() as u64;
            check(self.expected.is_none_or(|n| self.total <= n))?;
            if let Some(hash) = &mut self.hash {
                hash.add(chunk)
            }
            if header & 1 != 0 {
                break start;
            }
            out.write_all(chunk)?;
        };
        check(self.expected.is_none_or(|n| self.total == n))?;
        if self.summed {
            let sum = read(r, 4)? as u32;
            if self.hash.take().is_some_and(|hash| hash.finish() != sum) {
                return Err(fault(Fault::Checksum));
            }
        }
        // Damage to a frame of one block shows before any of it is written.
        out.write_all(&self.memory.history[last..self.at])
    }
}

/// The input, and how to get more of it.
struct Input<'a> {
    data: Vec<u8>,
    /// Where the bytes start that are not used yet, and where they end.
    at: usize,
    end: usize,
    /// Reads more. Nothing at the end of the input.
    more: &'a mut dyn FnMut(&mut [u8]) -> Result<usize>,
}
impl Input<'_> {
    /// Whether anything is left.
    fn ready(&mut self) -> Result<bool> {
        if self.at == self.end {
            self.end = (self.more)(&mut self.data)?;
            self.at = 0;
        }
        Ok(self.at != self.end)
    }
}
impl Read for Input<'_> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        self.ready()?;
        let n = out.len().min(self.end - self.at);
        out[..n].copy_from_slice(&self.data[self.at..][..n]);
        self.at += n;
        Ok(n)
    }
}

pub(super) fn read(r: &mut impl Read, n: usize) -> Result<u64> {
    let mut bytes = [0; 8];
    fill(r, &mut bytes[..n])?;
    Ok(u64::from_le_bytes(bytes))
}
fn fill(r: &mut impl Read, bytes: &mut [u8]) -> Result<()> {
    r.read_exact(bytes).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => fault(Fault::Truncated),
        _ => e,
    })
}

pub fn decode(input: impl Read, out: impl Write) -> Result<()> {
    decode_with(input, out, &Limits::default()).map(|_| ())
}

/// Decode every frame, and return the number of bytes written.
pub fn decode_with(input: impl Read, out: impl Write, limits: &Limits<'_>) -> Result<u64> {
    let (sum, rest) = all(input, out, limits)?;
    if rest.is_empty() {
        Ok(sum)
    } else {
        Err(fault(Fault::Trailing))
    }
}
/// Decode the frames at the start of the input. If something else follows them, return
/// what was read of it.
pub fn frames(input: impl Read, out: impl Write, limits: &Limits<'_>) -> Result<Vec<u8>> {
    Ok(all(input, out, limits)?.1)
}
fn all(mut input: impl Read, mut out: impl Write, limits: &Limits<'_>) -> Result<(u64, Vec<u8>)> {
    let mut more = |data: &mut [u8]| loop {
        match input.read(data) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            done => return done,
        }
    };
    let done = each(&mut more, &mut out, limits)?;
    out.flush()?;
    Ok(done)
}
/// The most to read at a time.
const INPUT: usize = 128 << 10;

fn each(
    more: &mut dyn FnMut(&mut [u8]) -> Result<usize>,
    out: &mut dyn Write,
    limits: &Limits<'_>,
) -> Result<(u64, Vec<u8>)> {
    let mut memory = KEPT.take().unwrap_or_default();
    let mut data = std::mem::take(&mut memory.input);
    data.resize(INPUT, 0);
    let (at, end) = (0, 0);
    let r = &mut Input {
        data,
        at,
        end,
        more,
    };
    let (mut sum, mut any, mut rest) = (0, false, Vec::new());
    while r.ready()? {
        let first = !any;
        any = true;
        let mut head = Vec::new();
        r.by_ref().take(4).read_to_end(&mut head)?;
        let word = <[u8; 4]>::try_from(&head[..]);
        let magic = word.map_or(0, u32::from_le_bytes);
        if magic >> 4 == 0x184d2a5 {
            let n = read(r, 4)?;
            if io::copy(&mut r.by_ref().take(n), &mut io::sink())? != n {
                return Err(fault(Fault::Truncated));
            }
            continue;
        }
        if magic != MAGIC {
            if !first {
                head.extend_from_slice(&r.data[r.at..r.end]);
                rest = head;
                break;
            }
            return Err(fault(match head.len() {
                4 => Fault::Unsupported,
                _ => Fault::Short,
            }));
        }
        let mut frame = open(r, memory, limits)?;
        frame.blocks(r, out)?;
        sum += frame.total;
        memory = frame.memory;
    }
    if !any {
        return Err(fault(Fault::Empty));
    }
    if memory.history.len() <= 16 * BLOCK {
        memory.input = std::mem::take(&mut r.data);
        KEPT.set(Some(memory));
    }
    Ok((sum, rest))
}

/// Read a frame's header, behind its magic number.
fn open(r: &mut Input, mut memory: Box<Memory>, limits: &Limits<'_>) -> Result<Frame> {
    let h = read(r, 1)? as usize;
    let single = h & 32 != 0;
    let mut window = 0u64;
    if !single {
        let x = read(r, 1)? as usize;
        let base = 1024u64 << (x >> 3);
        window = base + (base / 8) * (x as u64 & 7)
    }
    let id = read(r, [0, 1, 2, 4][h & 3])? as u32;
    let size = [usize::from(single), 2, 4, 8][h >> 6];
    let expected = read(r, size)? + if size == 2 { 256 } else { 0 };
    if h & 8 != 0 {
        return Err(fault(Fault::Reserved));
    }
    if id != 0 && limits.dictionary.is_none_or(|d| d.id != id) {
        return Err(fault(Fault::Dictionary));
    }
    if single {
        window = expected
    }
    if window > limits.window {
        return Err(fault(Fault::Window {
            need: window,
            limit: limits.window,
        }));
    }
    let window = window as usize;
    let max = window.min(BLOCK);
    if memory.literals.len() < max + SPARE {
        memory.literals.resize(max + SPARE, 0);
    }
    let summed = h & 4 != 0;
    let mut frame = Frame {
        known: [false; 3],
        offsets: [1, 4, 8],
        window,
        max,
        at: 0,
        old: 0,
        total: 0,
        expected: (size != 0).then_some(expected),
        summed,
        hash: (summed && limits.check).then(Hash::new),
        memory,
    };
    let memory = &mut *frame.memory;
    memory.tree.forget();
    if let Some(d) = limits.dictionary {
        for ((known, to), from) in frame
            .known
            .iter_mut()
            .zip(&mut memory.tables)
            .zip(&d.tables)
        {
            if let Some(from) = from {
                to.copy(from);
                *known = true;
            }
        }
        memory.tree = d.tree.clone();
        frame.offsets = d.offsets;
        frame.at = d.content.len();
        if memory.history.len() < frame.at {
            memory.history.resize(frame.at, 0);
        }
        memory.history[..frame.at].copy_from_slice(&d.content);
    }
    Ok(frame)
}
