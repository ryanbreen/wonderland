use super::*;
use crate::entropy::{Left, Reverse, Tree, MARGIN};
use std::cell::Cell as Slot;
use std::collections::VecDeque;
use std::sync::mpsc;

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

/// How a frame codes its blocks, as far as the next block depends on it.
#[derive(Default)]
struct Codes {
    tables: [Steps; 3],
    /// Which of the tables are set.
    known: [bool; 3],
    offsets: [u32; 3],
    tree: Tree,
}

/// What a frame needs and the next one can use again.
#[derive(Default)]
struct Memory {
    /// The window, and what follows it. Copies may write past the end of the
    /// data, up to `SPARE` bytes.
    history: Vec<u8>,
    literals: Vec<u8>,
    /// A compressed block, behind a margin.
    block: Vec<u8>,
    codes: Codes,
    /// Input that was read ahead.
    input: Vec<u8>,
    /// Memory for blocks that a thread reads.
    spare: Vec<Job>,
}
thread_local! {
    /// Many small files would spend most of their time on new memory.
    static KEPT: Slot<Option<Box<Memory>>> = const { Slot::new(None) };
}

struct Frame {
    memory: Box<Memory>,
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
    /// Read the codes of a large frame in a thread of their own. The input is a file, which never
    /// makes anyone wait.
    pub apart: bool,
}
impl Default for Limits<'_> {
    fn default() -> Self {
        Self {
            window: 128 << 20,
            dictionary: None,
            check: true,
            apart: false,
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

/// The sequences of a block, as they are read: how many literals each copies, how many bytes it
/// repeats, and from how far back.
struct Sequences<'a> {
    left: Left<'a>,
    tables: [&'a [Step; 512]; 3],
    states: [u32; 3],
    offsets: [u32; 3],
}
impl Sequences<'_> {
    /// The next one. The last of a block has no states behind it.
    #[inline(always)]
    fn next(&mut self, last: bool) -> Result<[u32; 3]> {
        let [lls, ofs, mls] = self.tables;
        let [ll, of, ml] = self.states;
        let l = lls[ll as usize & 511];
        let o = ofs[of as usize & 511];
        let m = mls[ml as usize & 511];
        let mut word = self.left.load()?;
        let value = o.base().wrapping_add(word.take(o.extra()));
        // The states take 26 bits at most, and a word has 57 or more.
        let much = l.extra().wrapping_add(o.extra()).wrapping_add(m.extra()) > 31;
        if much {
            self.left.set(&word);
            word = self.left.load()?;
        }
        let len = m.base().wrapping_add(word.take(m.extra()));
        let run = l.base().wrapping_add(word.take(l.extra()));
        if !last {
            if much {
                self.left.set(&word);
                word = self.left.load()?;
            }
            let ll = l.next().wrapping_add(word.take(l.bits()));
            let ml = m.next().wrapping_add(word.take(m.bits()));
            let of = o.next().wrapping_add(word.take(o.bits()));
            self.states = [ll, of, ml];
        }
        self.left.set(&word);
        // Section 3.1.1.5: small values name one of the last offsets. Which
        // it will be is hard to foresee, so nothing here is a branch.
        let [one, two, three] = self.offsets;
        let place = value.wrapping_add(u32::from(run == 0));
        let named = [one, one, two, three][place as usize & 3];
        let named = if place > 3 {
            one.wrapping_sub(1)
        } else {
            named
        };
        let new = value > 3;
        let next = if new { value.wrapping_sub(3) } else { named };
        let third = if new || place > 2 { two } else { three };
        let second = if new || place > 1 { one } else { two };
        self.offsets = [next, second, third];
        Ok([run, len, next])
    }
}

/// Where the sequences of a block copy from and to.
struct Spans<'a> {
    literals: &'a [u8],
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
    #[inline(always)]
    fn put(&mut self, [run, len, dist]: [u32; 3]) -> Result<()> {
        let [run, len, dist] = [run, len, dist].map(|n| n as usize);
        let at = self.at;
        let start = at.wrapping_add(run);
        let stop = start.wrapping_add(len);
        check(stop <= self.end)?;
        // Section 3.1.1.1.3: a dictionary stays within reach until the
        // frame's own data fill the window.
        let near = dist.wrapping_sub(1) < start && (dist <= self.window || start <= self.open);
        let back = dist.wrapping_sub(start);
        check(near || back.wrapping_sub(1) < self.old && dist <= self.window)?;
        let bytes: [u8; CHUNK] = *self.literals.first_chunk().ok_or_else(invalid)?;
        *self.history[at..].first_chunk_mut().unwrap() = bytes;
        let (head, rest) = self.literals.split_at_checked(run).ok_or_else(invalid)?;
        self.literals = rest;
        if run > CHUNK {
            self.history[at..start].copy_from_slice(head);
        }
        if near {
            repeat(self.history, start, dist, len);
        } else {
            repeat_old(self.history, self.old - back, start, dist, len);
        }
        self.at = stop;
        Ok(())
    }
}

/// Run `n` sequences. The result says where the data end, how many literals are left, and what
/// the last offsets were.
#[inline(always)]
fn run(from: Sequences, to: Spans, n: usize) -> Result<(usize, usize, [u32; 3])> {
    // Copies of this function's own can stay in registers.
    let (mut from, mut to) = (from, to);
    for more in (0..n).rev() {
        to.put(from.next(more == 0)?)?;
    }
    check(from.left.is_empty())?;
    Ok((to.at, to.literals.len(), from.offsets))
}

/// Read the sequences that fill `all`, and return what the last offsets were.
#[inline(always)]
fn note(from: Sequences, all: &mut [[u32; 3]]) -> Result<[u32; 3]> {
    let mut from = from;
    if let Some((last, all)) = all.split_last_mut() {
        for one in all {
            *one = from.next(false)?;
        }
        *last = from.next(true)?;
    }
    check(from.left.is_empty())?;
    Ok(from.offsets)
}
/// Run sequences that were read, as `run` does.
#[inline(always)]
fn replay(all: &[[u32; 3]], to: Spans) -> Result<(usize, usize)> {
    let mut to = to;
    for one in all {
        to.put(*one)?;
    }
    Ok((to.at, to.literals.len()))
}

impl Codes {
    /// Read a compressed block, which is behind a margin, up to its sequences. The result is
    /// how many literals and how many sequences it has.
    fn open<'a>(
        &'a mut self,
        block: &'a [u8],
        max: usize,
        literals: &mut [u8],
    ) -> Result<(usize, usize, Option<Sequences<'a>>)> {
        let mut b = &block[MARGIN..];
        let count = self.tree.literals(block, &mut b, max, literals)?;
        let h = num(&mut b, 1)?;
        let n = match h {
            0 => {
                check(b.is_empty())?;
                return Ok((count, 0, None));
            }
            1..=127 => h,
            255 => num(&mut b, 2)? + 0x7f00,
            _ => ((h - 128) << 8) + num(&mut b, 1)?,
        };
        check(n <= max / 3)?;
        let modes = num(&mut b, 1)?;
        check(modes & 3 == 0)?;
        for (i, (t, known)) in self.tables.iter_mut().zip(&mut self.known).enumerate() {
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
        let mut bits = Reverse::new(&block[block.len() - b.len() - MARGIN..])?;
        let states = [0, 1, 2].map(|i| bits.take(self.tables[i].log));
        let sequences = Sequences {
            left: bits.left(),
            tables: self.tables.each_ref().map(|t| &*t.list),
            states,
            offsets: self.offsets,
        };
        Ok((count, n, Some(sequences)))
    }
}

/// A block for the thread that reads the codes, and what that makes of it.
#[derive(Default)]
struct Job {
    header: usize,
    /// What the block holds, behind a margin.
    block: Vec<u8>,
    literals: Vec<u8>,
    count: usize,
    /// The first `n` are of this block.
    sequences: Vec<[u32; 3]>,
    n: usize,
    error: Option<io::Error>,
}
impl Job {
    /// Only these blocks have codes.
    fn compressed(&self) -> bool {
        (self.header >> 1) & 3 == 2
    }
    fn read(&mut self, codes: &mut Codes, max: usize) -> Result<()> {
        self.literals.resize(max + SPARE, 0);
        let (count, n, sequences) = codes.open(&self.block, max, &mut self.literals)?;
        (self.count, self.n) = (count, n);
        if let Some(from) = sequences {
            if self.sequences.len() < n {
                self.sequences.resize(n, [0; 3]);
            }
            let all = &mut self.sequences[..n];
            codes.offsets = bu_sys::newer(|| note(from, all))?;
        }
        Ok(())
    }
}
/// How much goes to that thread at once, in bytes of compressed blocks. To wake a thread can take
/// as long as to read a block, and one of the two is always the slower one, for which the other has
/// to wait.
const PIECE: usize = 128 << 10;
/// The most blocks of a piece.
const MOST: usize = 12;
/// How many pieces the thread can have.
const AHEAD: usize = 2;
/// So many bytes in `MOST` blocks are worth a thread, and so few are not.
const DENSE: usize = 192 << 10;
const THIN: usize = 8 << 10;
/// What must follow to make a thread worth its start.
const LARGE: u64 = 8 << 20;

impl Frame {
    /// Decode the compressed block in memory.
    fn block(&mut self) -> Result<()> {
        let max = self.max;
        let Memory {
            history,
            literals,
            block,
            codes,
            ..
        } = &mut *self.memory;
        let (count, n, sequences) = codes.open(block, max, literals)?;
        let end = self.at + max;
        let mut used = 0;
        if let Some(from) = sequences {
            let to = Spans {
                literals,
                history,
                at: self.at,
                end,
                window: self.window,
                open: open(self.at, self.window, self.total),
                old: self.old,
            };
            let left;
            (self.at, left, codes.offsets) = bu_sys::newer(|| run(from, to, n))?;
            used = literals.len() - left;
            check(used <= count)?;
        }
        self.rest(end, used, count, None)
    }
    /// Copy the literals behind the last sequence.
    fn rest(&mut self, end: usize, used: usize, count: usize, job: Option<&Job>) -> Result<()> {
        let memory = &mut *self.memory;
        let literals = job.map_or(&memory.literals, |job| &job.literals);
        let rest = &literals[used..count];
        check(self.at + rest.len() <= end)?;
        memory.history[self.at..][..rest.len()].copy_from_slice(rest);
        self.at += rest.len();
        Ok(())
    }
    /// Decode a compressed block whose codes were read. The result is where it starts in the
    /// history.
    fn replay(&mut self, job: &Job) -> Result<usize> {
        self.room(job.header >> 3);
        let start = self.at;
        let end = self.at + self.max;
        let to = Spans {
            literals: &job.literals,
            history: &mut self.memory.history,
            at: self.at,
            end,
            window: self.window,
            open: open(self.at, self.window, self.total),
            old: self.old,
        };
        let left;
        (self.at, left) = bu_sys::newer(|| replay(&job.sequences[..job.n], to))?;
        let used = job.literals.len() - left;
        check(used <= job.count)?;
        self.rest(end, used, job.count, Some(job))?;
        Ok(start)
    }

    /// Make room for one more block, of `n` bytes in the frame: go on over what is before the
    /// window, or grow.
    fn room(&mut self, n: usize) {
        // A last block is no larger than it says, or than what is missing.
        let most = self
            .expected
            .map_or(u64::MAX, |n| n.saturating_sub(self.total));
        let most = most.max(n as u64);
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
    fn blocks(&mut self, r: &mut Input, out: &mut dyn Write, limits: &Limits) -> Result<()> {
        let mut from = 0;
        // The last blocks, and the bytes of the compressed ones.
        let (mut count, mut size, mut dense) = (0, 0, false);
        loop {
            // Without a size, a quarter as much may follow as there was.
            let more = self
                .expected
                .map_or(self.total / 4, |n| n.saturating_sub(self.total));
            if limits.apart && dense && self.total >= from && more >= LARGE {
                if self.apart(r, out)? {
                    return Ok(());
                }
                // Data that a thread does not help are often so again.
                (from, dense) = (2 * self.total, false);
            }
            let header = read(r, 3)? as usize;
            let start = self.one(r, header)?;
            count += 1;
            if (header >> 1) & 3 == 2 {
                size += header >> 3;
            }
            if count == MOST {
                dense = size >= DENSE;
                (count, size) = (0, 0);
            }
            if self.pass(start, header, r, out)? {
                return Ok(());
            }
        }
    }
    /// Decode one block. The result is where it starts in the history.
    fn one(&mut self, mut r: &mut dyn Read, header: usize) -> Result<usize> {
        let n = header >> 3;
        check(n <= self.max)?;
        self.room(n);
        let start = self.at;
        let memory = &mut *self.memory;
        match (header >> 1) & 3 {
            0 => {
                fill(&mut r, &mut memory.history[start..start + n])?;
                self.at += n;
            }
            1 => {
                let byte = read(&mut r, 1)? as u8;
                memory.history[start..start + n].fill(byte);
                self.at += n;
            }
            2 => {
                memory.block.resize(MARGIN + n, 0);
                fill(&mut r, &mut memory.block[MARGIN..])?;
                self.block()?
            }
            _ => return Err(invalid()),
        }
        Ok(start)
    }
    /// Pass a block on. The result says whether it was the last one.
    fn pass(
        &mut self,
        start: usize,
        header: usize,
        r: &mut Input,
        out: &mut dyn Write,
    ) -> Result<bool> {
        let chunk = &self.memory.history[start..self.at];
        self.total += chunk.len() as u64;
        check(self.expected.is_none_or(|n| self.total <= n))?;
        if header & 1 == 0 {
            if let Some(hash) = &mut self.hash {
                hash.add(chunk);
            }
            out.write_all(chunk)?;
            return Ok(false);
        }
        check(self.expected.is_none_or(|n| self.total == n))?;
        if self.summed {
            let sum = read(r, 4)? as u32;
            if let Some(mut hash) = self.hash.take() {
                hash.add(chunk);
                if hash.finish() != sum {
                    return Err(fault(Fault::Checksum));
                }
            }
        }
        // Damage to a frame of one block shows before any of it is written.
        out.write_all(chunk)?;
        Ok(true)
    }

    /// Go on with the blocks while a thread reads the codes of those behind them. The result says
    /// whether that was all of them. If not, those that come have hardly any codes.
    fn apart(&mut self, r: &mut Input, out: &mut dyn Write) -> Result<bool> {
        let max = self.max;
        let (lend, borrowed) = mpsc::channel::<Codes>();
        let (give, pieces) = mpsc::channel::<Vec<Job>>();
        let (done, results) = mpsc::channel();
        std::thread::scope(|scope| {
            // Without a sender, the thread ends after the pieces that it has.
            let give = give;
            let work = move || {
                let mut codes = borrowed.recv().unwrap_or_default();
                for mut piece in pieces {
                    for job in piece.iter_mut().filter(|job| job.compressed()) {
                        job.error = job.read(&mut codes, max).err();
                    }
                    if done.send(piece).is_err() {
                        break;
                    }
                }
                codes
            };
            let Ok(thread) = std::thread::Builder::new().spawn_scoped(scope, work) else {
                return Ok(false);
            };
            let _ = lend.send(std::mem::take(&mut self.memory.codes));
            let mut spare = std::mem::take(&mut self.memory.spare);
            // What the thread has read, how many pieces it still has, and the next one for it.
            let mut read = VecDeque::new();
            let mut given = 0;
            let mut piece = Vec::new();
            let mut size = 0;
            // Whether it gets no more after that.
            let mut stop = false;
            // An error in what was read ahead comes after the blocks before it.
            let mut failed = None;
            let all = loop {
                if read.is_empty() {
                    if given > 0 {
                        let piece = results.recv();
                        let piece = piece.map_err(|_| io::Error::other("a thread failed"))?;
                        read = VecDeque::from(piece);
                        given -= 1;
                    }
                    while given < AHEAD && !stop {
                        match self.take(r, &mut spare) {
                            Ok(job) => {
                                if job.compressed() {
                                    size += job.header >> 3;
                                }
                                let last = job.header & 1 != 0;
                                piece.push(job);
                                let full = piece.len() == MOST;
                                stop = last || full && size < THIN;
                                if size < PIECE && !full && !stop {
                                    continue;
                                }
                            }
                            Err(e) => {
                                failed = Some(e);
                                stop = true;
                            }
                        }
                        // A thread that is gone shows above.
                        let _ = give.send(std::mem::take(&mut piece));
                        size = 0;
                        given += 1;
                    }
                }
                let Some(mut job) = read.pop_front() else {
                    if given > 0 {
                        continue;
                    }
                    if let Some(e) = failed {
                        return Err(e);
                    }
                    break false;
                };
                if let Some(e) = job.error.take() {
                    return Err(e);
                }
                let start = if job.compressed() {
                    self.replay(&job)?
                } else {
                    self.one(&mut &job.block[MARGIN..], job.header)?
                };
                let header = job.header;
                spare.push(job);
                if self.pass(start, header, r, out)? {
                    break true;
                }
            };
            drop(give);
            self.memory.spare = spare;
            self.memory.codes = thread.join().unwrap_or_default();
            Ok(all)
        })
    }
    /// Read the next block, and none of its codes.
    fn take(&self, r: &mut Input, spare: &mut Vec<Job>) -> Result<Job> {
        let header = read(r, 3)? as usize;
        let n = header >> 3;
        check(n <= self.max)?;
        let n = match (header >> 1) & 3 {
            0 | 2 => n,
            1 => 1,
            _ => return Err(invalid()),
        };
        let mut job = spare.pop().unwrap_or_default();
        job.header = header;
        job.block.resize(MARGIN + n, 0);
        fill(r, &mut job.block[MARGIN..])?;
        Ok(job)
    }
}
/// The end of the bytes that may still come before the window has passed the start.
fn open(at: usize, window: usize, total: u64) -> usize {
    let open = (window as u64).saturating_sub(total);
    at.saturating_add(usize::try_from(open).unwrap_or(usize::MAX))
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
pub fn decode_with(input: impl Read, mut out: impl Write, limits: &Limits<'_>) -> Result<u64> {
    let (sum, rest) = all(input, &mut out, limits)?;
    if rest.is_empty() {
        Ok(sum)
    } else {
        Err(fault(Fault::Trailing))
    }
}
/// Decode the frames at the start of the input. If something else follows them, return
/// what was read of it.
pub fn frames(input: impl Read, out: &mut dyn Write, limits: &Limits<'_>) -> Result<Vec<u8>> {
    Ok(all(input, out, limits)?.1)
}
fn all(mut input: impl Read, out: &mut dyn Write, limits: &Limits<'_>) -> Result<(u64, Vec<u8>)> {
    let mut more = |data: &mut [u8]| loop {
        match input.read(data) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            done => return done,
        }
    };
    let done = each(&mut more, out, limits)?;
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
        let mut frame = start(r, memory, limits)?;
        let done = frame.blocks(r, out, limits);
        sum += frame.total;
        memory = frame.memory;
        if done.is_err() {
            // Someone who wants only the start of each frame ends it like this, and comes again.
            keep(memory, &mut r.data);
            return done.map(|()| (sum, rest));
        }
    }
    if !any {
        return Err(fault(Fault::Empty));
    }
    keep(memory, &mut r.data);
    Ok((sum, rest))
}
/// Keep the memory for the next frames, if it is not much.
fn keep(mut memory: Box<Memory>, input: &mut Vec<u8>) {
    if memory.history.len() <= 16 * BLOCK {
        memory.input = std::mem::take(input);
        KEPT.set(Some(memory));
    }
}

/// Read a frame's header, behind its magic number.
fn start(r: &mut Input, mut memory: Box<Memory>, limits: &Limits<'_>) -> Result<Frame> {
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
    let codes = &mut memory.codes;
    codes.tree.forget();
    (codes.known, codes.offsets) = ([false; 3], [1, 4, 8]);
    if let Some(d) = limits.dictionary {
        for ((known, to), from) in (codes.known.iter_mut())
            .zip(&mut codes.tables)
            .zip(&d.tables)
        {
            if let Some(from) = from {
                to.copy(from);
                *known = true;
            }
        }
        codes.tree = d.tree.clone();
        codes.offsets = d.offsets;
        frame.at = d.content.len();
        if memory.history.len() < frame.at {
            memory.history.resize(frame.at, 0);
        }
        memory.history[..frame.at].copy_from_slice(&d.content);
    }
    Ok(frame)
}

/// Reads one frame that comes in parts, and gives each block as soon as all of it is there.
#[derive(Default)]
pub struct Unpacker {
    frame: Option<Frame>,
    /// What does not make a whole header or block yet.
    held: Vec<u8>,
    /// The largest window, if it is not the usual one.
    window: Option<u64>,
}
impl Unpacker {
    /// One that refuses a frame with a window of more than WINDOW bytes.
    pub fn limited(window: u64) -> Self {
        Self { window: Some(window), ..Self::default() }
    }
    /// Take the next PART of the frame, and write what is whole to OUT.
    pub fn unpack(&mut self, part: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut held = std::mem::take(&mut self.held);
        held.extend_from_slice(part);
        let mut used = 0;
        loop {
            match self.next(&held[used..], out)? {
                0 => break,
                n => used += n,
            }
        }
        held.drain(..used);
        self.held = held;
        Ok(())
    }
    /// Read the header or one block, and give its length, or 0 if it is not whole.
    fn next(&mut self, data: &[u8], out: &mut dyn Write) -> Result<usize> {
        let mut nothing = |_: &mut [u8]| Ok(0);
        let mut input = Input { data: Vec::new(), at: 0, end: 0, more: &mut nothing };
        let Some(frame) = &mut self.frame else {
            let Some(h) = data.get(4) else { return Ok(0) };
            if data[..4] != MAGIC.to_le_bytes() {
                return Err(fault(Fault::Unsupported));
            }
            let h = usize::from(*h);
            let single = h & 32 != 0;
            let size = 5 + usize::from(!single) + [0, 1, 2, 4][h & 3] + [usize::from(single), 2, 4, 8][h >> 6];
            let Some(header) = data.get(4..size) else { return Ok(0) };
            (input.data, input.end) = (header.to_vec(), header.len());
            let usual = Limits::default();
            let limits = Limits { window: self.window.unwrap_or(usual.window), ..usual };
            self.frame = Some(start(&mut input, Box::default(), &limits)?);
            return Ok(size);
        };
        let Some([a, b, c]) = data.first_chunk() else { return Ok(0) };
        let header = usize::from(*a) | usize::from(*b) << 8 | usize::from(*c) << 16;
        let size = if (header >> 1) & 3 == 1 { 1 } else { header >> 3 };
        let Some(mut body) = data.get(3..3 + size) else { return Ok(0) };
        let at = frame.one(&mut body, header)?;
        if frame.pass(at, header, &mut input, out)? {
            self.frame = None;
        }
        Ok(3 + size)
    }
}

/// Each part comes back whole, wherever the bytes of the frame are cut.
#[test]
fn a_frame_in_parts() {
    let words: Vec<u8> = (0..400_000_u32).map(|n| (n.wrapping_mul(n) >> 9) as u8 % 61).collect();
    let parts = [&words[..3], &words[..200_000], b"", &words[150_000..], &[7; 300_000]];
    let (mut stream, mut whole, mut slow) = (Stream::new(3), Unpacker::default(), Unpacker::default());
    let mut all = Vec::new();
    for part in parts {
        let (mut packed, mut out) = (Vec::new(), Vec::new());
        stream.pack(part, &mut packed).unwrap();
        stream.flush(&mut packed);
        whole.unpack(&packed, &mut out).unwrap();
        assert!(out == part);
        out.clear();
        for piece in packed.chunks(997) {
            slow.unpack(piece, &mut out).unwrap();
        }
        assert!(out == part);
        all.extend(packed);
    }
    // The words come twice, and the sevens are one block after another.
    assert!(all.len() < 400_000, "{}", all.len());
}
