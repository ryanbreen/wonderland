//! Frames, RFC 8878 section 3.1.1, from one matcher or from parallel jobs.
use super::*;
use crate::matcher::{Matcher, Part, PAD, UNKNOWN};
use crate::params::{Long, Params};
use crate::write::Packer;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::{mpsc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How to write one frame.
pub struct Settings<'a> {
    pub params: Params,
    pub long: Option<Long>,
    pub checksum: bool,
    /// The exact size of the input, when it is known.
    pub size: Option<u64>,
    /// Record that size in the frame header.
    pub store_size: bool,
    pub dictionary: Option<&'a Dictionary>,
    pub store_id: bool,
    /// Threads that compress, while this one reads and writes. Zero does all
    /// of it here, and finds a little more, as nothing is cut into jobs.
    pub workers: usize,
    /// Bytes for each parallel job. Zero derives it from the window.
    pub job: usize,
    /// History each job takes from the one before: 9 is a whole window, and
    /// each step down is half as much. 1 is none, and 0 lets the strategy say.
    pub overlap: u32,
    /// Restart at points the content chooses, so that a change to the input
    /// changes little of the output.
    pub rsyncable: bool,
    /// Store literals as they are, which is quicker to undo.
    pub plain: bool,
    /// Aim for compressed blocks of this size. Zero uses full blocks.
    pub block: usize,
    /// Change the level between these limits as the output keeps up or not.
    pub adapt: Option<(i32, i32, i32)>,
}

impl Settings<'_> {
    pub fn new(level: i32, size: Option<u64>) -> Self {
        Self {
            params: Params::new(level, size),
            long: None,
            checksum: true,
            size,
            store_size: true,
            dictionary: None,
            store_id: true,
            workers: 0,
            job: 0,
            overlap: 0,
            rsyncable: false,
            plain: false,
            block: 0,
            adapt: None,
        }
    }

    fn header(&self) -> (Vec<u8>, usize) {
        let size = self.size.filter(|_| self.store_size);
        let window = 1u64 << self.params.window;
        let single = size.is_some_and(|n| n <= window);
        let id = self.dictionary.map_or(0, |d| d.id);
        let id = if self.store_id { id } else { 0 };
        let id_code = match id {
            0 => 0,
            1..=0xff => 1,
            0x100..=0xffff => 2,
            _ => 3,
        };
        let size_code = match size {
            None | Some(..=0xff) => 0,
            Some(..=0x100ff) => 1,
            Some(..=0xffff_ffff) => 2,
            _ => 3,
        };
        let mut h = MAGIC.to_le_bytes().to_vec();
        h.push(
            size_code << 6 | u8::from(single) << 5 | u8::from(self.checksum) << 2 | id_code as u8,
        );
        if !single {
            h.push(((self.params.window - 10) << 3) as u8);
        }
        h.extend_from_slice(&id.to_le_bytes()[..[0, 1, 2, 4][id_code]]);
        if let Some(n) = size {
            let stored = if size_code == 1 { n - 256 } else { n };
            h.extend_from_slice(&stored.to_le_bytes()[..[1, 2, 4, 8][size_code as usize]]);
        }
        let limit = if single { size.unwrap_or(0) } else { window };
        (h, limit as usize)
    }
}

/// The input. What was read too far waits in `ahead`.
struct Source<R> {
    reader: R,
    ahead: Vec<u8>,
    ended: bool,
    hash: Option<Hash>,
    total: u64,
}
impl<R: Read> Source<R> {
    /// Read until `room` is full or the input ends, and return the count.
    fn read(&mut self, room: &mut [u8]) -> Result<usize> {
        let mut n = self.ahead.len().min(room.len());
        room[..n].copy_from_slice(&self.ahead[..n]);
        self.ahead.drain(..n);
        while n < room.len() && !self.ended {
            match self.reader.read(&mut room[n..]) {
                Ok(0) => self.ended = true,
                Ok(more) => n += more,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(n)
    }
    /// Append what follows the last block.
    fn close(&mut self, s: &Settings<'_>, out: &mut Vec<u8>) -> Result<()> {
        if s.size.is_some_and(|n| n != self.total) {
            return Err(fault(Fault::Size));
        }
        if let Some(hash) = self.hash.take() {
            out.extend(hash.finish().to_le_bytes());
        }
        Ok(())
    }
    /// Whether nothing is left, as far as is known.
    fn dry(&self) -> bool {
        self.ended && self.ahead.is_empty()
    }
    /// Whether nothing is left. This can wait for input.
    fn at_end(&mut self) -> Result<bool> {
        if self.ahead.is_empty() && !self.ended {
            let mut one = [0];
            let n = self.read(&mut one)?;
            self.ahead.extend(&one[..n]);
        }
        Ok(self.ahead.is_empty())
    }
}

/// Have at least `size` bytes. New memory is zero without being written.
fn extend(data: &mut Vec<u8>, size: usize) {
    if data.len() < size {
        let mut more = vec![0; size];
        more[..data.len()].copy_from_slice(data);
        *data = more;
    }
}

/// A piece of the input, behind what it can repeat.
struct Text {
    /// More bytes than are in use, by `PAD` at least.
    data: Vec<u8>,
    /// The end of what was read, and of what was described.
    len: usize,
    at: usize,
    /// The number of the first position.
    base: u32,
    /// Bytes of a dictionary at the front, while they can be used.
    dict: usize,
    low: usize,
    window: usize,
}
impl Text {
    /// Start behind `history`, in a buffer that is not in use any more.
    fn new(mut data: Vec<u8>, history: &[u8], dict: bool, window: usize) -> Self {
        let len = history.len();
        extend(&mut data, len + PAD);
        data[..len].copy_from_slice(history);
        Self {
            data,
            len,
            at: len,
            base: 1,
            dict: if dict { len } else { 0 },
            low: 0,
            window,
        }
    }
    /// Have `n` bytes ready, or all that are left.
    fn fill(&mut self, source: &mut Source<impl Read>, n: usize) -> Result<()> {
        while self.len < self.at + n && !source.dry() {
            let need = self.at + n + PAD;
            if need > self.data.len() {
                self.room(need);
            }
            // As far as asked, or as the buffer goes, so that a size that is
            // too large in a header costs nothing.
            let end = (self.at + n).min(self.data.len() - PAD);
            self.len += source.read(&mut self.data[self.len..end])?;
        }
        // A search sees some bytes past the end, which must not vary.
        self.data[self.len..][..PAD].fill(0);
        Ok(())
    }
    /// Read `size` bytes, or all there are, behind the history. `known` is
    /// what the whole input may have.
    fn load(
        &mut self,
        source: &mut Source<impl Read>,
        size: usize,
        known: Option<u64>,
    ) -> Result<()> {
        let end = self.at + size;
        let known = known.map_or(2 * BLOCK, |n| usize::try_from(n).unwrap_or(usize::MAX));
        // A size in a header can be wrong, so memory grows with the data.
        let mut goal = self.at + known.min(size).min(64 * BLOCK);
        while self.len < end && !source.dry() {
            extend(&mut self.data, goal + PAD);
            let to = end.min(self.data.len() - PAD);
            self.len += source.read(&mut self.data[self.len..to])?;
            if self.len == to && to < end {
                // Only the exact size ends here, which one more byte tells.
                if source.at_end()? {
                    break;
                }
                goal = end.min((2 * goal).max(self.at + 2 * BLOCK));
            }
        }
        self.data[self.len..][..PAD].fill(0);
        Ok(())
    }
    /// Forget what the window has left behind, or take more memory.
    fn room(&mut self, need: usize) {
        let full = self.window + self.window.clamp(8 * BLOCK, 512 * BLOCK);
        let whole = self.dict != 0 && self.at - self.dict <= self.window;
        if self.data.len() < full || whole {
            let size = (2 * self.data.len()).max(2 * BLOCK);
            let size = if whole { size } else { size.min(full) };
            extend(&mut self.data, size.max(need));
            return;
        }
        let cut = self.at - self.window;
        self.data.copy_within(cut..self.len, 0);
        self.len -= cut;
        self.at -= cut;
        self.base += cut as u32;
        self.low = self.low.saturating_sub(cut);
        self.dict = 0;
    }
    /// The next `n` bytes, and what they can repeat.
    fn part(&mut self, n: usize) -> Part<'_> {
        let (start, end) = (self.at, self.at + n);
        self.at = end;
        // Once the frame is larger than the window the dictionary is gone.
        let mut reach = self.window;
        if self.dict != 0 {
            if end - self.dict <= self.window {
                reach = usize::MAX;
            } else {
                self.low = self.dict;
                self.dict = 0;
            }
        }
        Part {
            data: &self.data,
            base: self.base,
            low: self.low,
            start,
            end,
            reach,
        }
    }
    /// The text before the first block, to learn from.
    fn history(&self) -> Part<'_> {
        Part {
            data: &self.data,
            base: self.base,
            low: self.low,
            start: self.at,
            end: self.len,
            reach: usize::MAX,
        }
    }
}

/// Finds repeats and writes blocks.
struct Worker {
    matcher: Matcher,
    packer: Packer,
    /// The most pieces to divide a block into, and the fewest bytes of each.
    pieces: (usize, usize),
    /// All positions so far are below this one.
    base: u32,
    /// Memory for a text, and for its blocks.
    spare: Vec<u8>,
    packed: Vec<u8>,
}
thread_local! {
    /// Many small files would spend most of their time on new memory.
    static KEPT: Cell<Option<Box<Worker>>> = const { Cell::new(None) };
}
impl Worker {
    fn new(p: Params, long: Option<Long>) -> Self {
        Self {
            matcher: Matcher::new(p, long),
            packer: Packer::new(),
            pieces: pieces(&p),
            base: 1,
            spare: Vec::new(),
            packed: Vec::new(),
        }
    }
    fn retune(&mut self, p: Params) {
        self.matcher.retune(p);
        self.pieces = pieces(&p);
    }
    fn restart(&mut self, p: Params) {
        self.matcher.restart(p);
        self.pieces = pieces(&p);
    }
    /// Go on with a text that this worker has not seen.
    fn start(&mut self, text: &mut Text, first: bool, dictionary: Option<&Dictionary>) {
        self.packer.reset();
        self.matcher.reset(match (first, dictionary) {
            (true, None) => [1, 4, 8],
            (true, Some(d)) => {
                if let Some(known) = &d.known {
                    self.packer.learn(known);
                }
                d.offsets
            }
            _ => [UNKNOWN; 3],
        });
        let number = dictionary.filter(|_| first).map(|d| d.number);
        if let Some(base) = number.and_then(|n| self.matcher.recall(n)) {
            text.base = base;
            self.number(text);
            return;
        }
        text.base = self.base;
        self.number(text);
        self.matcher.prime(text.history());
        if let Some(number) = number {
            self.matcher.keep(number, text.base);
        }
    }
    /// Keep the numbers of all positions within the bits that the search has for them.
    fn number(&mut self, text: &mut Text) {
        let last = u32::try_from(text.data.len()).ok();
        let last = last.and_then(|n| text.base.checked_add(n));
        if last.is_some_and(|last| last <= self.matcher.last()) {
            return;
        }
        self.matcher.renumber(text.base - 1);
        text.base = 1;
    }

    /// Encode the next `n` bytes as blocks of `size` bytes, and mark the last
    /// one when the frame ends with it.
    fn blocks(&mut self, text: &mut Text, mut n: usize, s: &Sizes, end: bool, out: &mut Vec<u8>) {
        let mut size = s.limit;
        if s.target != 0 {
            size = s.target.min(s.limit);
        }
        loop {
            let len = size.min(n);
            n -= len;
            let part = text.part(len);
            let piece = &part.data[part.start..part.end];
            let start = out.len();
            let end = end && n == 0;
            let head = |shown: usize, kind: usize| {
                let bytes = (shown << 3 | kind << 1 | usize::from(end)).to_le_bytes();
                [bytes[0], bytes[1], bytes[2]]
            };
            if len > 3 && piece.iter().all(|b| *b == piece[0]) {
                out.extend(head(len, 1));
                out.push(piece[0]);
            } else {
                let known = self.matcher.recent;
                self.matcher.block(part);
                let (most, least) = self.pieces;
                let most = if s.target != 0 { 1 } else { most };
                let most = most.min(len / least).max(1);
                if !self.packer.pack(&self.matcher.found, len, most, end, out) {
                    // The decoder sees no sequences here, and keeps its offsets.
                    self.matcher.recent = known;
                    out.truncate(start);
                    out.extend(head(len, 0));
                    out.extend_from_slice(piece);
                }
            }
            let payload = out.len() - start - 3;
            if s.target != 0 {
                size =
                    (len.max(1) * s.target / payload.max(1)).clamp(s.target.min(s.limit), s.limit);
            }
            if n == 0 {
                self.base = text.base + text.len as u32;
                return;
            }
        }
    }
}
/// The most pieces to divide a block into, and the fewest bytes of each.
fn pieces(p: &Params) -> (usize, usize) {
    match p.strategy {
        ..=2 => (4, 16 << 10),
        3..=6 => (8, 16 << 10),
        _ => (8, 2 << 10),
    }
}
struct Sizes {
    /// The largest block.
    limit: usize,
    /// What a block should have once it is compressed, or zero.
    target: usize,
}

/// The first point after which a rolling hash of 32 bytes has 19 zero bits.
fn sync_point(data: &[u8]) -> Option<usize> {
    const WIDTH: usize = 32;
    const MIX: u64 = 0x9e37_79b9_7f4a_7c15;
    let oldest = (0..WIDTH).fold(1u64, |n, _| n.wrapping_mul(MIX));
    let mut hash = 0u64;
    for (i, &b) in data.iter().enumerate() {
        hash = hash.wrapping_mul(MIX).wrapping_add(u64::from(b) + 1);
        if i >= WIDTH {
            hash = hash.wrapping_sub(oldest.wrapping_mul(u64::from(data[i - WIDTH]) + 1));
            if hash >> 45 == 0 {
                return Some(i + 1);
            }
        }
    }
    None
}

/// A short input doesn't need tables for the whole window.
fn fitted(mut p: Params, positions: usize) -> Params {
    let log = positions.max(1 << 10).ilog2() + 2;
    p.chain = p.chain.min(log);
    p.hash = p.hash.min(log);
    p
}

struct Job {
    text: Text,
    first: bool,
    end: bool,
}

/// What the threads share.
struct Shared<'a> {
    s: &'a Settings<'a>,
    sizes: Sizes,
    /// The number of the job whose turn it is to add to the checksum.
    hash: Mutex<(usize, Option<Hash>)>,
    turn: Condvar,
    /// Memory to use again: for texts, and for blocks.
    texts: Mutex<Vec<Vec<u8>>>,
    packs: Mutex<Vec<Vec<u8>>>,
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Compress jobs until there are no more.
fn work(
    shared: &Shared,
    jobs: &Mutex<mpsc::Receiver<(usize, Job)>>,
    done: mpsc::Sender<(usize, Vec<u8>)>,
) {
    let s = shared.s;
    let mut worker = Worker::new(s.params, s.long);
    worker.packer.plain = s.plain;
    loop {
        let next = lock(jobs).recv();
        let Ok((number, mut job)) = next else {
            return;
        };
        let text = &mut job.text;
        let mut hash = lock(&shared.hash);
        while hash.0 != number {
            hash = shared
                .turn
                .wait(hash)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if let Some(hash) = &mut hash.1 {
            hash.add(&text.data[text.at..text.len]);
        }
        hash.0 += 1;
        drop(hash);
        shared.turn.notify_all();
        worker.start(text, job.first, s.dictionary);
        let mut packed = lock(&shared.packs).pop().unwrap_or_default();
        packed.clear();
        let n = text.len - text.at;
        worker.blocks(text, n, &shared.sizes, job.end, &mut packed);
        lock(&shared.texts).push(job.text.data);
        if done.send((number, packed)).is_err() {
            return;
        }
    }
}

/// The history that each job takes from the one before.
fn overlap(s: &Settings<'_>) -> usize {
    // zstd(1): 9 is a whole window, and each step down is half as much. The
    // default is between 6 and 9, by the strategy.
    let log = match (s.overlap, s.params.strategy) {
        (0, ..=4) => 6,
        (0, 5 | 6) => 7,
        (0, 7 | 8) => 8,
        (0, _) => 9,
        (n, _) => n.min(9),
    };
    (1usize << s.params.window >> (9 - log)) * usize::from(log > 1)
}

/// Read and write here, and compress in threads. The output does not depend on
/// their number.
fn parallel<R: Read>(
    s: &Settings<'_>,
    source: &mut Source<R>,
    mut text: Text,
    size: usize,
    out: &mut impl Write,
    sizes: Sizes,
) -> Result<()> {
    let overlap = overlap(s);
    let window = text.window;
    let shared = Shared {
        s,
        sizes,
        hash: Mutex::new((0, source.hash.take())),
        turn: Condvar::new(),
        texts: Mutex::default(),
        packs: Mutex::default(),
    };
    let (send, jobs) = mpsc::channel();
    let jobs = Mutex::new(jobs);
    let (done, results) = mpsc::channel();
    std::thread::scope(|scope| -> Result<()> {
        // Without a sender, the threads end after the jobs that they have.
        let send = send;
        let mut done = Some(done);
        let most = s.workers.max(1);
        let (mut threads, mut sent, mut written) = (0, 0, 0);
        let mut early = BTreeMap::new();
        let mut last = false;
        loop {
            // One job waits, so that no thread does.
            while !last && sent - written < most + most.div_ceil(4) {
                let mut fresh = false;
                if s.rsyncable {
                    if let Some(at) = sync_point(&text.data[text.at..text.len]) {
                        let rest = &text.data[text.at + at..text.len];
                        source.ahead.splice(..0, rest.iter().copied());
                        text.len = text.at + at;
                        text.data[text.len..][..PAD].fill(0);
                        fresh = true;
                    }
                }
                last = source.at_end()?;
                source.total += (text.len - text.at) as u64;
                let keep = if fresh {
                    0
                } else {
                    overlap.min(text.len - text.at)
                };
                let data = lock(&shared.texts).pop().unwrap_or_default();
                let history = &text.data[text.len - keep..text.len];
                let next = Text::new(data, history, false, window);
                let job = Job {
                    text: std::mem::replace(&mut text, next),
                    first: sent == 0,
                    end: last,
                };
                if threads < most {
                    threads += 1;
                    let (shared, jobs) = (&shared, &jobs);
                    let done = done.clone().ok_or_else(|| io::Error::other("no channel"))?;
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || work(shared, jobs, done))?;
                }
                // A thread that is gone shows below.
                let _ = send.send((sent, job));
                sent += 1;
                if !last {
                    // There is more than one job, so this one is likely full.
                    text.load(source, size, Some(size as u64))?;
                }
            }
            if last {
                done = None;
            }
            if written == sent {
                return Ok(());
            }
            let (number, packed) = results
                .recv()
                .map_err(|_| io::Error::other("a worker failed"))?;
            early.insert(number, packed);
            while let Some(packed) = early.remove(&written) {
                out.write_all(&packed)?;
                lock(&shared.packs).push(packed);
                written += 1;
            }
        }
    })?;
    source.hash = shared
        .hash
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .1;
    Ok(())
}

/// Compress in this thread.
fn serial<R: Read>(
    s: &Settings<'_>,
    source: &mut Source<R>,
    mut text: Text,
    head: &[u8],
    out: &mut impl Write,
    sizes: Sizes,
) -> Result<()> {
    let limit = sizes.limit;
    let mut params = s.params;
    text.fill(source, limit + 1)?;
    if source.ended {
        params = fitted(params, text.len);
    }
    let mut worker = match KEPT.take() {
        Some(mut worker) if s.long.is_none() => {
            worker.retune(params);
            worker
        }
        _ => Box::new(Worker::new(params, s.long)),
    };
    worker.packer.plain = s.plain;
    worker.start(&mut text, true, s.dictionary);
    let mut packed = std::mem::take(&mut worker.packed);
    packed.clear();
    packed.extend_from_slice(head);
    let mut spent = [Duration::ZERO; 2];
    let mut level = s.adapt.map_or(0, |a| a.0);
    let mut count = 0;
    loop {
        text.fill(source, limit + 1)?;
        worker.number(&mut text);
        let n = limit.min(text.len - text.at);
        let end = source.dry() && text.at + n == text.len;
        let start = Instant::now();
        if let Some(hash) = &mut source.hash {
            hash.add(&text.data[text.at..][..n]);
        }
        source.total += n as u64;
        worker.blocks(&mut text, n, &sizes, end, &mut packed);
        let middle = Instant::now();
        if !end && (packed.len() >= BLOCK / 2 || s.adapt.is_some()) {
            out.write_all(&packed)?;
            packed.clear();
        }
        if end {
            source.close(s, &mut packed)?;
            out.write_all(&packed)?;
            if worker.matcher.is_small() && text.data.len() <= 16 * BLOCK {
                worker.spare = text.data;
                worker.packed = packed;
                KEPT.set(Some(worker));
            }
            return Ok(());
        }
        spent[0] += middle - start;
        spent[1] += middle.elapsed();
        count += 1;
        let Some((first, low, high)) = s.adapt else {
            continue;
        };
        if count % 8 != 0 {
            continue;
        }
        // Compress harder while the output is what holds us up, and then go
        // back to the level that was asked for.
        let next = if spent[1] > spent[0] {
            level + 1
        } else {
            (level - 1).max(first.min(level))
        };
        let next = next.clamp(low, high);
        if next != level {
            level = next;
            let Params { window, rows, .. } = s.params;
            worker.restart(Params {
                window,
                rows,
                ..Params::new(level, s.size)
            });
            // The most recent text is worth the time to learn it again.
            let mut recent = text.history();
            recent.low = recent.low.max(recent.start.saturating_sub(1 << 20));
            worker.matcher.prime(recent);
        }
        spent = [Duration::ZERO; 2];
    }
}

/// Write one frame, and return the size of its input.
pub fn encode_with(input: impl Read, mut out: impl Write, s: &Settings<'_>) -> Result<u64> {
    let (mut head, limit) = s.header();
    let mut source = Source {
        reader: input,
        ahead: Vec::new(),
        ended: false,
        hash: s.checksum.then(Hash::new),
        total: 0,
    };
    let sizes = Sizes {
        limit: limit.clamp(1, BLOCK),
        target: s.block,
    };
    let content = s.dictionary.map_or(&[][..], |d| &d.content);
    let kept = KEPT.take().map(|mut worker| {
        let data = std::mem::take(&mut worker.spare);
        KEPT.set(Some(worker));
        data
    });
    let mut data = kept.unwrap_or_default();
    if let Some(known) = s.size.filter(|_| !content.is_empty()) {
        // A large dictionary is not copied again when there is no more room behind it.
        let most = known.min(limit as u64) as usize;
        extend(&mut data, content.len() + most + BLOCK + PAD);
    }
    let mut text = Text::new(data, content, true, limit);
    let window = 1usize << s.params.window;
    let size = if s.job == 0 { 4 * window } else { s.job };
    let size = size.clamp(512 << 10, 1 << 30).max(overlap(s));
    let shares = s.workers > 0 && s.adapt.is_none() && s.long.is_none() || s.rsyncable;
    if shares {
        text.load(&mut source, size, s.size)?;
    }
    if shares && (s.rsyncable || !source.at_end()?) {
        out.write_all(&head)?;
        parallel(s, &mut source, text, size, &mut out, sizes)?;
        head.clear();
        source.close(s, &mut head)?;
        out.write_all(&head)?;
    } else {
        serial(s, &mut source, text, &head, &mut out, sizes)?;
    }
    out.flush()?;
    Ok(source.total)
}

pub fn encode(input: impl Read, out: impl Write, level: i32, checksum: bool) -> Result<()> {
    let settings = Settings {
        checksum,
        ..Settings::new(level, None)
    };
    encode_with(input, out, &settings).map(|_| ())
}

/// One frame that goes out in parts and never ends. After each `flush` a reader can have all that went in.
pub struct Stream {
    head: Vec<u8>,
    text: Text,
    worker: Worker,
    sizes: Sizes,
}
impl Stream {
    pub fn new(level: i32) -> Self {
        let settings = Settings { checksum: false, ..Settings::new(level, None) };
        let (head, limit) = settings.header();
        let mut text = Text::new(Vec::new(), &[], true, limit);
        let mut worker = Worker::new(settings.params, None);
        worker.start(&mut text, true, None);
        Self { head, text, worker, sizes: Sizes { limit: limit.clamp(1, BLOCK), target: 0 } }
    }
    /// Pack PART, and put each block that gets full behind OUT.
    pub fn pack(&mut self, part: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let mut source = Source { reader: part, ahead: Vec::new(), ended: false, hash: None, total: 0 };
        loop {
            self.text.fill(&mut source, self.sizes.limit)?;
            if self.text.len - self.text.at < self.sizes.limit {
                return Ok(());
            }
            self.flush(out);
        }
    }
    /// Put what waits behind OUT as a block.
    pub fn flush(&mut self, out: &mut Vec<u8>) {
        let n = self.text.len - self.text.at;
        if n > 0 {
            out.append(&mut self.head);
            self.worker.number(&mut self.text);
            self.worker.blocks(&mut self.text, n, &self.sizes, false, out);
        }
    }
}
