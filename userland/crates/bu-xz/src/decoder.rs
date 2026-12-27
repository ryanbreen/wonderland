use super::{container::*, filter::Stage, model::*, pool::Pool, *};
use io::{BufReader, Result};
use std::cell::{Cell, RefCell};
mod burst;

// Bytes between writes. The ring extends the dictionary by as much, so
// that the part being written and the copies past a match stay clear of
// the bytes a distance can reach.
const FLUSH: usize = 1 << 16;
// The same where a limit leaves less than a MiB beside the dictionary. Then the ring, the copy
// for the filters, the tables, and the buffers fit into what `decoder_memory` counts.
const TIGHT: usize = 4096;

struct Input<'a, R> {
    r: BufReader<R>,
    pos: usize,
    end: usize,
    meter: &'a mut Meter,
}
impl<R: Read> Input<'_, R> {
    #[cold]
    fn maybe(&mut self) -> Result<Option<u8>> {
        require(self.pos < self.end)?;
        self.meter.charge(1)?;
        let mut b = [0];
        if self.r.read(&mut b)? == 0 {
            return Ok(None);
        }
        self.pos += 1;
        Ok(Some(b[0]))
    }
    #[inline(always)]
    fn byte(&mut self) -> Result<u8> {
        use io::BufRead;
        if let Some(&b) = self.r.buffer().first() {
            require(self.pos < self.end)?;
            self.meter.charge(1)?;
            self.r.consume(1);
            self.pos += 1;
            return Ok(b);
        }
        self.maybe()?.ok_or_else(|| error(EOF))
    }
    fn fill(&mut self, mut out: &mut [u8]) -> Result<()> {
        // A limit counts byte by byte.
        while out.len() > 64 && self.meter.limit == u64::MAX {
            require(out.len() <= self.end - self.pos)?;
            let n = match self.r.read(out) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if n == 0 {
                return Err(error(EOF));
            }
            self.meter.charge(n)?;
            self.pos += n;
            out = &mut out[n..];
        }
        for b in out {
            *b = self.byte()?
        }
        Ok(())
    }
    fn size(&mut self) -> Result<usize> {
        Ok(1 + u16::from_be_bytes([self.byte()?, self.byte()?]) as usize)
    }
}

// Pavlov, "Range Decoder" and "The Bit Decoding with Probability Model".
struct Range<'a, 'm, R> {
    input: &'a mut Input<'m, R>,
    range: u32,
    code: u32,
}
impl<R: Read> Range<'_, '_, R> {
    // Normalize before consuming the next bit, so an incomplete final
    // normalization cannot suppress an already decoded symbol.
    #[inline(always)]
    fn normalize(&mut self) -> Result<()> {
        if self.range < TOP {
            self.range <<= 8;
            self.code = self.code << 8 | u32::from(self.input.byte()?);
        }
        Ok(())
    }
}
impl<R: Read> Bits for Range<'_, '_, R> {
    #[inline(always)]
    fn split(&mut self, p: Option<u16>, _: usize) -> Result<usize> {
        self.normalize()?;
        // Normalization preserves code < range. A modelled split partitions
        // the entire interval, but a direct split drops an odd final code.
        let (bound, upper) = match p {
            Some(prob) => {
                let bound = (self.range >> 11) * u32::from(prob);
                (bound, self.range - bound)
            }
            None => (self.range >> 1, self.range >> 1),
        };
        let (remainder, below) = self.code.overflowing_sub(bound);
        self.code = if below { self.code } else { remainder };
        self.range = if below { bound } else { upper };
        if p.is_none() && self.code >= self.range {
            return Err(error(BAD));
        }
        Ok(usize::from(!below))
    }
}

pub(super) enum Check {
    None,
    C32(u32),
    C64(u64),
    Sha(Box<dyn bu_hash::Digest>),
    Reserved(usize),
}
impl Check {
    pub(super) fn new(id: u8) -> Self {
        match id {
            0 => Self::None,
            1 => Self::C32(0),
            4 => Self::C64(0),
            10 => Self::Sha(bu_hash::new("sha256", None).unwrap()),
            _ => Self::Reserved(4 << ((id - 1) / 3)),
        }
    }
    pub(super) fn update(&mut self, data: &[u8]) {
        match self {
            Self::C32(n) => *n = bu_crc::crc32(*n, data),
            Self::C64(n) => *n = bu_crc::crc64(*n, data),
            Self::Sha(h) => h.update(data),
            _ => (),
        }
    }
    pub(super) fn bytes(self) -> Result<Vec<u8>> {
        Ok(match self {
            Self::None => vec![],
            Self::C32(n) => n.to_le_bytes().to_vec(),
            Self::C64(n) => n.to_le_bytes().to_vec(),
            Self::Sha(h) => h.finish(),
            Self::Reserved(_) => return Err(error("Unsupported integrity check")),
        })
    }
    fn verify(self, i: &mut Input<impl Read>, ignore: bool) -> Result<()> {
        if ignore {
            let n = if let Self::Reserved(n) = self {
                n
            } else {
                self.bytes()?.len()
            };
            return i.fill(&mut vec![0; n]);
        }
        for b in self.bytes()? {
            require(i.byte()? == b)?
        }
        Ok(())
    }
}

// History stores the raw LZMA bytes. The filters (.xz 5.3) work on a copy,
// before the integrity check.
struct Window<'a, W> {
    out: &'a mut W,
    // A ring that doubles up to size + piece before it first wraps.
    history: Vec<u8>,
    // Bytes between writes, FLUSH or TIGHT.
    piece: usize,
    // What a block may come to, if the history is no ring but all of it.
    whole: Option<usize>,
    size: usize,
    // Bytes since the dictionary reset, and the ring index of the next.
    pos: usize,
    at: usize,
    // Ring index of the first byte not yet written.
    done: usize,
    total: u64,
    filtered: Vec<u8>,
    stages: Vec<Stage>,
    check: Check,
}
impl<'a, W: Write> Window<'a, W> {
    fn new(
        out: &'a mut W,
        size: usize,
        limit: usize,
        check: u8,
        filters: Vec<Filter>,
    ) -> Result<Self> {
        // Budget the dictionary before consuming any payload. Grow on demand
        // so that a tiny file with a large preset stays small.
        let need = decoder_memory(size, &filters);
        if need > limit {
            // xz 5.8.1 names no more than the first MiB. That is right only for a lower limit.
            let need = if limit <= MIB { MIB } else { need };
            return Err(io::Error::other(MemoryNeeded(need)));
        }
        Ok(Self {
            out,
            history: vec![],
            piece: if limit - size < MIB { TIGHT } else { FLUSH },
            whole: None,
            size,
            pos: 0,
            at: 0,
            done: 0,
            total: 0,
            filtered: vec![],
            stages: filters.into_iter().map(|f| Stage::new(f, false)).collect(),
            check: Check::new(check),
        })
    }
    #[inline(always)]
    fn get(&self, d: usize) -> Result<u8> {
        require(d <= self.pos && d <= self.size)?;
        let from = if d <= self.at {
            self.at
        } else {
            self.at + self.history.len()
        };
        Ok(self.history[from - d])
    }
    fn flush(&mut self) -> Result<()> {
        self.pass(false)
    }
    /// Write what is left, with the bytes that the filters held back.
    fn finish(&mut self) -> Result<()> {
        self.pass(true)
    }
    /// Write what is left after `result`. The filters hold back the start of what can be an
    /// instruction. Before damage it goes out as it is, and before a missing end it does not,
    /// both as in the original.
    fn close(&mut self, result: Result<()>) -> Result<()> {
        self.flush()?;
        match result {
            Err(e) if e.kind() == io::ErrorKind::InvalidData && e.to_string() != EOF => {
                self.finish().and(Err(e))
            }
            result => result.and_then(|()| self.finish()),
        }
    }
    fn pass(&mut self, end: bool) -> Result<()> {
        let raw = &self.history[self.done..self.at];
        if raw.is_empty() && (!end || self.stages.is_empty()) {
            return Ok(());
        }
        self.done = self.at;
        let bytes = if self.stages.is_empty() {
            raw
        } else {
            self.filtered.clear();
            // No more than that, with room for what each filter held back.
            self.filtered.reserve_exact(raw.len() + 64);
            self.filtered.extend_from_slice(raw);
            for stage in &mut self.stages {
                stage.run(&mut self.filtered, 0, end);
            }
            &self.filtered
        };
        self.out.write_all(bytes)?;
        self.check.update(bytes);
        Ok(())
    }
    // Unwritten bytes form one contiguous slice of the ring.
    #[inline]
    fn advance(&mut self, n: usize) -> Result<()> {
        self.pos += n;
        self.total += n as u64;
        self.at += n;
        if self.at - self.done >= self.piece {
            self.flush()?;
        }
        Ok(())
    }
    // Make room for n bytes at the cursor unless the ring has its full
    // length. Wrap once the cursor reaches the end.
    #[inline]
    fn reserve(&mut self, n: usize) -> Result<()> {
        if self.history.len() - self.at < n {
            self.grow(n)?;
        }
        Ok(())
    }
    #[cold]
    fn grow(&mut self, n: usize) -> Result<()> {
        let old = self.history.len();
        let len = (2 * old).max(old + n).max(4096).min(self.size + self.piece);
        self.history
            .try_reserve_exact(len - old)
            .map_err(|_| error("Memory allocation failed"))?;
        self.history.resize(len, 0);
        if self.at == len {
            self.flush()?;
            self.at = 0;
            self.done = 0;
        }
        Ok(())
    }
    fn push(&mut self, b: u8) -> Result<()> {
        self.reserve(1)?;
        self.history[self.at] = b;
        self.advance(1)
    }
    fn run(
        &mut self,
        i: &mut Input<impl Read>,
        model: &mut Model,
        state: &mut State,
        len: u64,
        chunk: bool,
    ) -> Result<()> {
        let mut init = [0; 5];
        i.fill(&mut init)?;
        let code = u32::from_be_bytes(init[1..].try_into().unwrap());
        require(init[0] == 0 && code != u32::MAX)?;
        let mut rc = Range {
            input: i,
            range: u32::MAX,
            code,
        };
        let mut left = len;
        loop {
            if let burst::Stop::End = self.burst(&mut rc, model, state, &mut left)? {
                rc.normalize()?;
                return require(!chunk && (len == u64::MAX || left == 0) && rc.code == 0);
            }
            if left == 0 {
                rc.normalize()?;
            }
            if left == 0 && rc.code == 0 {
                return Ok(());
            }
            require(!chunk || left != 0)?;
            let prev = if self.pos == 0 { 0 } else { self.get(1)? };
            let predicted = if state.kind >= 7 {
                self.get(state.reps[0])?
            } else {
                0
            };
            let token = model.token(&mut rc, *state, self.pos, prev, predicted, Token::End)?;
            if matches!(token, Token::End) {
                rc.normalize()?;
                return require(!chunk && (len == u64::MAX || left == 0) && rc.code == 0);
            }
            // Release only the prefix that fits the declared size. The
            // oversized match is still a data error (ignore fixture).
            let n = token.len().min(left as usize);
            rc.input.meter.charge(n)?;
            left -= n as u64;
            state.advance(token);
            if let Token::Literal(b) = token {
                self.push(b)?
            } else {
                for _ in 0..n {
                    self.push(self.get(state.reps[0])?)?;
                }
            }
            require(n == token.len())?;
        }
    }
    // Raw LZMA2 packets still seed subsequent matches. Bound each copy
    // by the input buffer and the history ring.
    fn stored(&mut self, i: &mut Input<impl Read>, mut left: usize) -> Result<()> {
        use io::BufRead;

        i.meter.charge(left)?;
        if i.meter.limit != u64::MAX {
            for _ in 0..left {
                self.push(i.byte()?)?;
            }
            return Ok(());
        }
        while left != 0 {
            i.meter.charge(1)?;
            let input = i.r.fill_buf()?;
            if input.is_empty() {
                return Err(error(EOF));
            }
            let wanted = left.min(input.len()).min(self.piece);
            self.reserve(wanted)?;
            let len = wanted.min(self.history.len() - self.at);
            self.history[self.at..][..len].copy_from_slice(&input[..len]);
            i.r.consume(len);
            i.meter.charge(len - 1)?;
            i.pos += len;
            left -= len;
            self.advance(len)?;
        }
        Ok(())
    }
    // LZMA2 packet control and sizes, Wikipedia oldid 1375472761.
    fn chunks(&mut self, i: &mut Input<impl Read>) -> Result<()> {
        let mut model = None;
        let mut prop = None;
        let mut state = State::default();
        loop {
            let control = i.byte()?;
            if control == 0 {
                return Ok(());
            }
            if control == 1 || control >= 224 {
                // No distance reaches back past a reset, so reuse the ring.
                self.flush()?;
                self.pos = 0;
                if self.whole.is_none() {
                    (self.at, self.done) = (0, 0);
                }
                prop = None
            } else {
                require(self.pos != 0)?
            }
            // A block that comes to more than it says is damaged, but what fits goes out.
            let room = self.whole.map_or(usize::MAX, |n| n - self.at);
            if control <= 2 {
                let n = i.size()?;
                self.stored(i, n.min(room))?;
                require(n <= room)?;
                model = None;
                continue;
            }
            require(control >= 128)?;
            let n = ((control as u64 & 31) << 16) + i.size()? as u64;
            let packed = i.size()?;
            if control >= 192 {
                prop = Some(i.byte()?)
            }
            if control >= 160 {
                // The next one takes the memory of the last.
                drop(model.take());
                model = Some(Model::new(prop.ok_or_else(|| error(BAD))?, true)?);
                state = State::default()
            }
            i.end = i.pos.checked_add(packed).ok_or_else(|| error(BAD))?;
            self.run(
                i,
                model.as_mut().ok_or_else(|| error(BAD))?,
                &mut state,
                n.min(room as u64),
                true,
            )?;
            require(i.pos == i.end && n <= room as u64)?;
            i.end = usize::MAX;
        }
    }
}

fn legacy(i: &mut Input<impl Read>, out: &mut impl Write, opt: Options, prop: u8) -> Result<()> {
    // Pavlov, "lzma file format" and "LZMA Decoding modes".
    if prop >= 225 {
        return Err(error(FORMAT));
    }
    let mut h = [0; 12];
    i.fill(&mut h)?;
    let dict = le(&h) as usize;
    if opt.format == Format::Auto
        && dict != u32::MAX as usize
        && !dict.is_power_of_two()
        && !(dict.is_multiple_of(3) && (dict / 3).is_power_of_two())
    {
        return Err(error(FORMAT));
    }
    let len = u64::from_le_bytes(h[4..].try_into().unwrap());
    // Only codes with more contexts than LZMA2 allows need more than the usual memory.
    let tables = (1536usize << (prop % 9 + prop / 9 % 5)).saturating_sub(1536 << 4);
    let mut window = Window::new(
        out,
        dict.max(4096),
        opt.memory.saturating_sub(tables),
        0,
        vec![],
    )?;
    let result = window.run(
        i,
        &mut Model::new(prop, false)?,
        &mut State::default(),
        len,
        false,
    );
    window.flush()?;
    result?;
    require(opt.single || i.maybe()?.is_none())
}

thread_local! {
    // The memory of a window, for the next block that needs no thread, also one of another
    // file. `Blocks::spare` counts it.
    static KEPT: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

// `kept` is the memory of an earlier window. No distance reaches what it still
// holds. If the block may come to `whole` bytes, it is room for all of them, and gets them.
fn payload(
    i: &mut Input<impl Read>,
    out: &mut impl Write,
    opt: Options,
    id: u8,
    desc: Block,
    kept: &mut Vec<u8>,
    whole: Option<usize>,
) -> Result<(u64, usize)> {
    let mut window = Window::new(out, desc.dict, opt.memory, id, desc.filters)?;
    window.history = std::mem::take(kept);
    window.whole = whole;
    if whole.is_none() {
        shorten(&mut window.history, desc.dict + window.piece);
    }
    let data = i.pos;
    let result = window.chunks(i);
    let result = window.close(result);
    if whole.is_some() {
        *kept = std::mem::take(&mut window.history);
        kept.truncate(window.at);
    }
    result?;
    if whole.is_none() && window.history.len() <= 16 * MIB {
        *kept = std::mem::take(&mut window.history);
    }
    let packed = i.pos - data;
    require(
        desc.packed.is_none_or(|n| n == packed as u64)
            && desc.unpacked.is_none_or(|n| n == window.total),
    )?;
    let padding = packed.wrapping_neg() & 3;
    for _ in 0..padding {
        require(i.byte()? == 0)?
    }
    window.check.verify(i, opt.ignore_check)?;
    Ok((window.total, padding))
}

// Give back what is there beyond `n` bytes.
fn shorten(memory: &mut Vec<u8>, n: usize) {
    memory.truncate(n);
    memory.shrink_to(n);
}

// What a block needs, and a later one can use again: its input, its result, and
// its window.
#[derive(Default)]
struct Memory {
    bytes: Vec<u8>,
    data: Vec<u8>,
    window: Vec<u8>,
}
impl Memory {
    fn size(&self) -> usize {
        self.bytes.capacity() + self.data.capacity() + self.window.capacity()
    }
    // Hold no more than the next block is charged for. A small block with the
    // memory of a large one would keep that out of the budget.
    fn fit(&mut self, packed: usize, expanded: usize, dict: usize) {
        let all = [
            (&mut self.bytes, packed),
            (&mut self.data, expanded + burst::ROOM),
        ];
        for (memory, n) in all {
            if memory.capacity() < n {
                // Growing can take the old memory and the new at once.
                *memory = vec![];
            }
            shorten(memory, n);
        }
        shorten(&mut self.window, dict + FLUSH);
    }
}

// Only blocks that advertise both sizes can be scheduled independently.
// Decode into fixed slices, even if a block lies about its expanded length.
struct Job {
    memory: Memory,
    expanded: usize,
    desc: Block,
}
struct Done {
    memory: Memory,
    // Whether the block was good. If not, the data are what came before.
    result: Result<()>,
}
impl Job {
    fn run(self, opt: Options, id: u8) -> Done {
        let mut memory = self.memory;
        let data = &mut memory.data;
        // Without a filter, the block is all the history that it needs.
        let whole = self.desc.filters.is_empty().then_some(self.expanded);
        let size = self.expanded + if whole.is_some() { burst::ROOM } else { 0 };
        if data.capacity() < size {
            // New memory is zero without being written, but only this says if there is any.
            if Vec::<u8>::new().try_reserve_exact(size).is_err() {
                let result = Err(error("Memory allocation failed"));
                data.clear();
                return Done { memory, result };
            }
            *data = vec![0; size];
        }
        data.resize(size, 0);
        let mut meter = Meter::default();
        let mut src = Input {
            r: BufReader::new(memory.bytes.as_slice()),
            pos: 0,
            end: usize::MAX,
            meter: &mut meter,
        };
        if whole.is_some() {
            let result = payload(&mut src, &mut io::sink(), opt, id, self.desc, data, whole);
            let result = result.map(|_| ());
            return Done { memory, result };
        }
        let kept = &mut memory.window;
        let mut dst = data.as_mut_slice();
        let result = payload(&mut src, &mut dst, opt, id, self.desc, kept, None)
            .map(|_| ())
            .map_err(|e| {
                if e.kind() == io::ErrorKind::WriteZero {
                    error(BAD)
                } else {
                    e
                }
            });
        let left = dst.len();
        data.truncate(self.expanded - left);
        Done { memory, result }
    }
}

// The blocks that wait for a thread, or for their turn to be written.
struct Blocks<'scope, 'env> {
    pool: Pool<'scope, 'env, Job, Done>,
    run: &'env (dyn Fn(Job) -> Done + Sync),
    // The first block, until there is a second. One needs no thread.
    first: Option<Job>,
    // What each block needs, and the sum.
    costs: std::collections::VecDeque<usize>,
    used: usize,
    // What the blocks need and all that is kept come to no more than this.
    budget: usize,
    // Memory to use again.
    kept: Vec<Memory>,
}
impl<'scope, 'env> Blocks<'scope, 'env> {
    fn new(
        scope: &'scope std::thread::Scope<'scope, 'env>,
        workers: usize,
        run: &'env (dyn Fn(Job) -> Done + Sync),
        opt: Options,
    ) -> Self {
        Self {
            pool: Pool::new(scope, workers, run),
            run,
            first: None,
            costs: Default::default(),
            used: 0,
            budget: opt.memory.min(if opt.mt_memory == 0 {
                256 * MIB
            } else {
                opt.mt_memory
            }),
            kept: vec![],
        }
    }
    // Make room for `need` bytes beside what the blocks need, before anything takes them. All
    // that is kept counts, whichever block or file left it.
    fn spare(&mut self, need: usize) {
        let room = self.budget.saturating_sub(self.used.saturating_add(need));
        let window = KEPT.take();
        let mut size = self.kept.iter().map(Memory::size).sum::<usize>() + window.capacity();
        while size > room && !self.kept.is_empty() {
            size -= self.kept.remove(0).size();
        }
        if size <= room {
            KEPT.set(window);
        }
    }
    // Decode a block in this thread, after all that wait. `held` is what the caller still has.
    fn alone(
        &mut self,
        i: &mut Input<impl Read>,
        out: &mut impl Write,
        (opt, id): (Options, u8),
        desc: Block,
        held: usize,
    ) -> Result<(u64, usize)> {
        // The block takes this window itself, so it is a part of what it needs.
        let mut window = KEPT.take();
        self.spare(desc.dict.saturating_add(MIB + held));
        let result = payload(i, out, opt, id, desc, &mut window, None);
        KEPT.set(window);
        result
    }
    fn add(&mut self, job: Job, cost: usize) -> Result<()> {
        self.costs.push_back(cost);
        self.used += cost;
        if self.costs.len() == 1 {
            self.first = Some(job);
            return Ok(());
        }
        if let Some(first) = self.first.take() {
            self.pool.submit(first)?;
        }
        self.pool.submit(job)
    }
    // Write the oldest block. False if there is none.
    fn write(&mut self, out: &mut impl Write, meter: &mut Meter) -> Result<bool> {
        let done = match self.first.take() {
            Some(job) => Some((self.run)(job)),
            None => self.pool.next()?,
        };
        let Some(done) = done else { return Ok(false) };
        self.used -= self.costs.pop_front().unwrap_or(0);
        meter.charge(done.memory.data.len())?;
        out.write_all(&done.memory.data)?;
        done.result?;
        self.kept.push(done.memory);
        Ok(true)
    }
    fn drain(&mut self, out: &mut impl Write, meter: &mut Meter) -> Result<()> {
        while self.write(out, meter)? {}
        Ok(())
    }
}

/// The sizes of the blocks of a stream, in their order, to compare with others. Beyond the
/// first ones it holds a digest, as a damaged index can go on without an end.
#[derive(Default)]
struct Records {
    held: Vec<u8>,
    digest: Option<Box<dyn bu_hash::Digest>>,
}
impl Records {
    fn add(&mut self, packed: u64, unpacked: u64) {
        put(&mut self.held, packed);
        put(&mut self.held, unpacked);
        if self.held.len() >= 4096 {
            let new = || bu_hash::new("sha256", None).unwrap();
            self.digest.get_or_insert_with(new).update(&self.held);
            self.held.clear();
        }
    }
    fn same(self, other: Self) -> bool {
        let sum = |digest: Option<Box<dyn bu_hash::Digest>>| digest.map(|d| d.finish());
        self.held == other.held && sum(self.digest) == sum(other.digest)
    }
}

// Expand the blocks of a stream. Returns how many there are, and a digest of
// what the index must say about them.
fn blocks(
    i: &mut Input<impl Read>,
    out: &mut impl Write,
    (opt, id): (Options, u8),
    workers: usize,
    pending: &mut Blocks,
) -> Result<(u64, Records)> {
    let mut records = Records::default();
    let mut count = 0;
    let budget = pending.budget;
    // One block waits, so that no thread does.
    let most = workers + 1;
    let head = |i: &mut Input<_>| -> Result<Option<(usize, Block)>> {
        let b = i.byte()?;
        if b == 0 {
            return Ok(None);
        }
        let start = i.pos - 1;
        let mut bytes = vec![0; (1 + b as usize) * 4];
        bytes[0] = b;
        i.fill(&mut bytes[1..])?;
        Ok(Some((start, block(&bytes)?)))
    };
    loop {
        let next = head(i);
        if !matches!(next, Ok(Some(_))) {
            // The end, or an error, comes after the blocks before it.
            pending.drain(out, i.meter)?;
        }
        let Some((start, desc)) = next? else {
            return Ok((count, records));
        };
        let sizes = desc.packed.zip(desc.unpacked).and_then(|(p, u)| {
            // Keep small blocks on the caller. Step-limited decoders charge
            // work synchronously, before an expansion can take place.
            if workers < 2 || i.meter.limit != u64::MAX || u < 4096 {
                return None;
            }
            let check = if id == 0 { 0 } else { 4usize << ((id - 1) / 3) };
            let total = (p as usize).next_multiple_of(4).checked_add(check)?;
            let cost = total
                .checked_add(u as usize)?
                .checked_add(desc.dict + MIB)?;
            (cost <= budget / 2).then_some((total, u as usize, cost))
        });
        let padding;
        let unpacked;
        if let Some((n, expanded, cost)) = sizes {
            while pending.costs.len() >= most || cost > budget - pending.used {
                pending.write(out, i.meter)?;
            }
            let mut memory = pending.kept.pop().unwrap_or_default();
            memory.fit(n, expanded, desc.dict);
            pending.spare(cost);
            let data = &mut memory.bytes;
            data.try_reserve_exact(n - data.len())
                .map_err(|_| error("Memory allocation failed"))?;
            data.resize(n, 0);
            let from = i.pos;
            if let Err(end) = i.fill(data) {
                // Give out the part of the block that came before the end of the input.
                data.truncate(i.pos - from);
                (memory.data, memory.window) = Default::default();
                pending.drain(out, i.meter)?;
                let mut rest = Input {
                    r: BufReader::new(data.as_slice()),
                    pos: 0,
                    end: usize::MAX,
                    meter: &mut *i.meter,
                };
                return pending
                    .alone(&mut rest, out, (opt, id), desc, n)
                    .and(Err(end));
            }
            padding = (desc.packed.unwrap() as usize).wrapping_neg() & 3;
            unpacked = expanded as u64;
            let job = Job {
                memory,
                expanded,
                desc,
            };
            pending.add(job, cost)?;
        } else {
            pending.drain(out, i.meter)?;
            (unpacked, padding) = pending.alone(i, out, (opt, id), desc, 0)?;
        }
        records.add((i.pos - start - padding) as u64, unpacked);
        count += 1;
    }
}

fn stream(i: &mut Input<impl Read>, out: &mut impl Write, opt: Options) -> Result<()> {
    let mut h = [0; 12];
    h[0] = MAGIC[0];
    i.fill(&mut h[1..])?;
    let id = header(&h)?;
    let cpu = processors();
    let workers = if opt.threads == 0 {
        cpu
    } else {
        cpu.min(opt.threads)
    };
    let run = |job: Job| {
        let done = job.run(opt, id);
        // A thread that waits holds nothing that the budget does not know of.
        Model::forget();
        done
    };
    let (count, records) = std::thread::scope(|scope| {
        let mut pending = Blocks::new(scope, workers, &run, opt);
        blocks(i, out, (opt, id), workers, &mut pending)
    })?;
    let start = i.pos - 1;
    let mut sum = bu_crc::crc32(0, &[0]);
    let mut indexed = Records::default();
    let mut take = || {
        let b = i.byte()?;
        sum = bu_crc::crc32(sum, &[b]);
        Ok(b)
    };
    require(vli(&mut take)? == count)?;
    for _ in 0..count {
        indexed.add(vli(&mut take)?, vli(&mut take)?);
    }
    require(indexed.same(records))?;
    while !(i.pos - start).is_multiple_of(4) {
        require(i.byte()? == 0)?;
        sum = bu_crc::crc32(sum, &[0])
    }
    let mut checksum = [0; 4];
    i.fill(&mut checksum)?;
    require(le(&checksum) == sum)?;
    let size = i.pos - start;
    i.fill(&mut h)?;
    verify_footer(&h, size, id)
}

// Lzip manual, section 5, File format. Version 0 predates the
// member-size field (xz(1), lzip compatibility).
fn lzip(i: &mut Input<impl Read>, out: &mut impl Write, o: Options) -> Result<()> {
    loop {
        let start = i.pos;
        let mut h = [0; 6];
        i.fill(&mut h)?;
        require(&h[..4] == b"LZIP")?;
        if h[4] > 1 {
            return Err(error(UNSUPPORTED));
        }
        let log = h[5] & 31;
        require((12..=29).contains(&log))?;
        let base = 1usize << log;
        let dict = base - (base >> 4) * usize::from(h[5] >> 5);
        require(dict >= 4096)?;
        let mut w = Window::new(out, dict, o.memory, 1, vec![])?;
        let result = w.run(
            i,
            &mut Model::new(DEFAULT_PROP, false)?,
            &mut State::default(),
            u64::MAX,
            false,
        );
        w.flush()?;
        result?;
        w.check.verify(i, o.ignore_check)?;
        let mut size = [0; 8];
        i.fill(&mut size)?;
        require(u64::from_le_bytes(size) == w.total)?;
        if h[4] == 1 {
            i.fill(&mut size)?;
            require(u64::from_le_bytes(size) == (i.pos - start) as u64)?;
        }
        if o.single {
            return Ok(());
        }
        // xz(1) permits trailing non-member data after a lzip archive.
        use io::BufRead;
        if i.r.fill_buf()?.first() != Some(&b'L') {
            return Ok(());
        }
    }
}
fn raw(i: &mut Input<impl Read>, out: &mut impl Write, o: Options) -> Result<()> {
    let filters = o.filters.into_iter().rev().flatten().collect();
    let mut w = Window::new(out, o.dict(), o.memory, 0, filters)?;
    let result = if o.lzma1 {
        w.run(
            i,
            &mut Model::new(o.prop, true)?,
            &mut State::default(),
            u64::MAX,
            false,
        )
    } else {
        w.chunks(i)
    };
    w.close(result)?;
    require(o.single || i.maybe()?.is_none())
}

fn probe(r: impl Read, opt: Options) -> Result<(Vec<u8>, Option<Format>)> {
    // Bound lookahead at the size of the legacy header.
    let mut prefix = vec![];
    if opt.format != Format::Raw {
        r.take(13).read_to_end(&mut prefix)?;
    }
    let xz = prefix.starts_with(MAGIC) && matches!(opt.format, Format::Auto | Format::Xz);
    let lz = prefix.starts_with(b"LZIP") && matches!(opt.format, Format::Auto | Format::Lzip);
    // ZIP entries can declare any dictionary size. Only -dcf, which copies
    // what it does not recognize, tests the header of a named format.
    let named = opt.format == Format::Lzma;
    let alone = named && !opt.passthrough
        || ((named || opt.format == Format::Auto) && prefix.len() == 13 && prefix[0] < 225 && {
            let d = le(&prefix[1..]);
            let size = u64::from(le(&prefix[9..])) << 32 | u64::from(le(&prefix[5..]));
            // Observed on xz 5.8.1: a known size above 2^38 is not LZMA.
            (size == u64::MAX || size <= 1 << 38)
                && (d == u32::MAX
                    || d.is_power_of_two()
                    || (d.is_multiple_of(3) && (d / 3).is_power_of_two()))
        });
    let format = if xz {
        Some(Format::Xz)
    } else if lz {
        Some(Format::Lzip)
    } else if alone {
        Some(Format::Lzma)
    } else {
        (opt.format == Format::Raw).then_some(Format::Raw)
    };
    Ok((prefix, format))
}

/// Consume just the decoder's lookahead before reporting a suffix warning.
pub fn check_format(r: impl Read, opt: Options) -> Result<()> {
    probe(r, opt)?.1.map(|_| ()).ok_or_else(|| error(FORMAT))
}

/// The output of streams that can be tiny, in larger pieces. All of it goes out before the
/// input is asked for more, as that can take long.
struct Gathered<'a> {
    out: &'a mut dyn Write,
    held: Vec<u8>,
    most: usize,
}
impl Gathered<'_> {
    fn send(&mut self) -> Result<()> {
        if self.held.is_empty() {
            return Ok(());
        }
        let sent = self.out.write_all(&self.held);
        self.held.clear();
        sent
    }
}
struct Shared<'a, 'b>(&'a RefCell<Gathered<'b>>);
struct Ahead<'a, 'b, R>(R, Shared<'a, 'b>);
impl<R: Read> Read for Ahead<'_, '_, R> {
    fn read(&mut self, to: &mut [u8]) -> Result<usize> {
        self.1.flush()?;
        self.0.read(to)
    }
}
impl Write for Shared<'_, '_> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let mut to = self.0.borrow_mut();
        if to.held.len() + data.len() > to.most {
            to.send()?;
        }
        if data.len() > to.most {
            return to.out.write(data);
        }
        to.held.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> Result<()> {
        self.0.borrow_mut().send()
    }
}

pub(super) fn read(
    mut r: &mut dyn Read,
    out: &mut dyn Write,
    opt: Options,
    meter: &mut Meter,
) -> Result<Vec<u8>> {
    let (prefix, format) = probe(&mut r, opt)?;
    // Replay the sniffed bytes even when -dcf copies an unrecognized stream.
    let mut source = prefix.as_slice().chain(r);
    if format != Some(Format::Xz) {
        // Only the blocks of an .xz file use and count what a block of another file left.
        KEPT.take();
    }
    let Some(format) = format else {
        if opt.passthrough {
            let mut data = [0; 16384];
            loop {
                let n = source.read(&mut data)?;
                if n == 0 {
                    break;
                }
                meter.charge(2 * n)?;
                out.write_all(&data[..n])?;
            }
            return Ok(vec![]);
        }
        // Rejected lookahead does not pass through Input::maybe.
        meter.charge(prefix.len().max(1))?;
        return Err(error(FORMAT));
    };
    // Without a limit, the memory is no matter.
    let most = if opt.memory == usize::MAX {
        32 << 10
    } else {
        TIGHT
    };
    let held = Vec::new();
    let out = &RefCell::new(Gathered { out, held, most });
    let mut i = Input {
        r: BufReader::new(Ahead(source, Shared(out))),
        meter,
        pos: 0,
        end: usize::MAX,
    };
    // What comes before damage goes out.
    let result = formats(&mut i, &mut Shared(out), opt, format);
    let sent = Shared(out).flush();
    result.and(sent)?;
    Ok(i.r.buffer().to_vec())
}

/// Expand all that belongs to the first stream, or to the file.
fn formats(
    i: &mut Input<impl Read>,
    out: &mut impl Write,
    opt: Options,
    format: Format,
) -> Result<()> {
    if format == Format::Raw {
        return raw(i, out, opt);
    }
    if format == Format::Lzip {
        return lzip(i, out, opt);
    }
    let b = i.maybe()?.ok_or_else(|| error(FORMAT))?;
    if format == Format::Lzma {
        return legacy(i, out, opt, b);
    }
    let mut result = stream(i, out, opt);
    loop {
        result?;
        if opt.single {
            return Ok(());
        }
        loop {
            match i.maybe()? {
                None => return Ok(()),
                Some(0) => {
                    for _ in 0..3 {
                        require(i.maybe()? == Some(0))?
                    }
                }
                Some(x) if x == MAGIC[0] => break,
                Some(_) => {
                    // What is shorter than a header can be the start of one.
                    i.fill(&mut [0; 11])?;
                    return Err(error(BAD));
                }
            }
        }
        result = stream(i, out, opt).map_err(|e| {
            if e.to_string() == FORMAT {
                return error(BAD);
            }
            e
        });
    }
}
#[test]
fn what_blocks_leave_behind_stays_in_the_budget() {
    // Each large block is charged 3.3 MiB, and could leave its memory to a
    // small one that is charged 1.3 MiB.
    let list: Vec<usize> = (0..8)
        .flat_map(|_| [2 * MIB].into_iter().chain([8192; 8]))
        .collect();
    let data = vec![0; list.iter().sum()];
    let opt = Options {
        format: Format::Xz,
        level: 0,
        threads: 2,
        block_size: 2 * MIB,
        memory: 8 * MIB,
        mt_memory: 8 * MIB,
        ..Options::default()
    };
    let mut frame = vec![];
    let all = Options {
        memory: usize::MAX,
        ..opt
    };
    let split: Vec<_> = list.iter().map(|&n| (n, all)).collect();
    encoder::write(data.as_slice(), &mut frame, all, &split).unwrap();
    let mut out = vec![];
    let mut meter = Meter::default();
    let mut input = Input {
        r: BufReader::new(&frame[12..]),
        meter: &mut meter,
        pos: 12,
        end: usize::MAX,
    };
    let run = |job: Job| job.run(opt, opt.check);
    std::thread::scope(|scope| {
        let mut pending = Blocks::new(scope, 8, &run, opt);
        let (count, _) = blocks(&mut input, &mut out, (opt, opt.check), 8, &mut pending).unwrap();
        assert_eq!(count, list.len() as u64);
        let kept: usize = pending.kept.iter().map(Memory::size).sum();
        assert!(kept > 0 && kept <= opt.memory, "{kept}");
    });
    assert!(out == data);
}
// What the decoder holds is no more than the limit that it accepts.
#[test]
fn a_limit_holds_what_is_taken() {
    let mut x = 1u32;
    let data: Vec<u8> = (0..300_000usize)
        .map(|i| {
            x = x.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            // Stretches that are stored, and stretches of short and long matches.
            match i >> 14 & 3 {
                0 => (x >> 24) as u8,
                1 => (i % 700 / 3) as u8,
                _ => (x >> 24) as u8 & 3,
            }
        })
        .collect();
    let chains = [
        [None; 3],
        [Some(Filter::Delta(1)), None, None],
        [
            Some(Filter::Branch(Branch::X86, 0)),
            Some(Filter::Branch(Branch::Ia64, 0)),
            Some(Filter::Delta(3)),
        ],
    ];
    for (filters, dict) in chains.into_iter().flat_map(|f| [(f, 4096), (f, 70_000)]) {
        let mut opt = Options {
            format: Format::Raw,
            threads: 1,
            prop: 2 * 45 + 4,
            filters,
            ..Options::default()
        };
        opt.search.dict = dict;
        let mut frame = vec![];
        encode(data.as_slice(), &mut frame, opt).unwrap();
        let filters: Vec<_> = filters.into_iter().rev().flatten().collect();
        let limit = decoder_memory(dict, &filters);
        opt.memory = limit;
        let mut out = vec![];
        decode(frame.as_slice(), &mut out, opt, &mut Meter::default()).unwrap();
        assert!(out == data);

        out.clear();
        let mut input = Input {
            r: BufReader::new(frame.as_slice()),
            meter: &mut Meter::default(),
            pos: 0,
            end: usize::MAX,
        };
        let mut window = Window::new(&mut out, dict, limit, 0, filters.clone()).unwrap();
        window.chunks(&mut input).unwrap();
        window.finish().unwrap();
        let tables = size_of::<Model>() + (16 * size_of::<[u16; 768]>());
        // What is gathered can take up to twice its size.
        let buffers = input.r.capacity() + 2 * TIGHT;
        let used = window.history.capacity() + window.filtered.capacity() + tables + buffers;
        assert!(used <= limit, "{used} of {limit}");
        assert!(Window::new(&mut vec![], dict, limit - 1, 0, filters).is_err());
    }
    // The tables of an old file can be large. They are not kept for the next one.
    drop(Model::new(4 * 9 + 8, false).unwrap());
    assert_eq!(Model::new(0, true).unwrap().lit.capacity(), 1);

    // What one file leaves counts for the next, of any kind and with any number of threads.
    struct Watch {
        out: Vec<u8>,
        need: usize,
        limit: usize,
        most: usize,
    }
    impl Write for Watch {
        fn write(&mut self, data: &[u8]) -> Result<usize> {
            let kept = KEPT.take();
            self.most = self.most.max(kept.capacity());
            let held = kept.capacity() + self.need;
            assert!(held <= self.limit, "{held} of {}", self.limit);
            KEPT.set(kept);
            self.out.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    let small = &data[..100_000];
    let large = vec![0; 3 * MIB + 200_000];
    let pack = |data: &[u8], format, threads, dict| {
        let mut opt = Options {
            format,
            threads,
            level: 0,
            lzma1: format != Format::Xz,
            block_size: if threads == 1 { 0 } else { 60_000 },
            ..Options::default()
        };
        opt.search.dict = dict;
        let mut frame = vec![];
        encode(data, &mut frame, opt).unwrap();
        frame
    };
    let mut lzip = b"LZIP\x01\x10".to_vec();
    lzip.extend(pack(small, Format::Raw, 1, 1 << 16));
    lzip.extend(bu_crc::crc32(0, small).to_le_bytes());
    lzip.extend((small.len() as u64).to_le_bytes());
    lzip.extend((lzip.len() as u64 + 8).to_le_bytes());
    let limit = 3 * MIB + (256 << 10);
    // Each with what it takes beside a window that is kept. Only blocks that state their sizes,
    // as those of the second, go to threads, and are charged a MiB beside the dictionary and
    // their result. Other blocks of an .xz file take that window themselves.
    let files = [
        (pack(&large, Format::Xz, 1, 3 * MIB), &large[..], 0),
        (
            pack(small, Format::Xz, 2, 1 << 16),
            small,
            MIB + (1 << 16) + 60_000,
        ),
        (
            pack(small, Format::Lzma, 1, 1 << 16),
            small,
            decoder_memory(1 << 16, &[]),
        ),
        (lzip, small, decoder_memory(1 << 16, &[])),
    ];
    for threads in [1, 2, 4] {
        // Every three that can follow each other are somewhere in this order.
        let order = "000100200301101201302102202303103203311121131221231321332223233300";
        let mut most = 0;
        for file in order.bytes().map(|b| usize::from(b - b'0')) {
            let (frame, data, need) = &files[file];
            let need = if file == 1 && (threads == 1 || processors() == 1) {
                0
            } else {
                *need
            };
            let opt = Options {
                threads,
                memory: limit,
                mt_memory: limit,
                ..Options::default()
            };
            let mut to = Watch {
                out: vec![],
                need,
                limit,
                most: 0,
            };
            decode(frame.as_slice(), &mut to, opt, &mut Meter::default()).unwrap();
            assert!(to.out == *data);
            most = most.max(to.most);
        }
        // Where it fits, a window is kept beside the blocks of threads.
        assert!(threads == 1 || processors() == 1 || most > 0);
    }
}
#[test]
fn odd_range_partition() {
    // A modelled one gets the extra code. A direct bit has two equal
    // halves, so the last code is invalid even before normalization.
    let mut input = Input {
        r: BufReader::new(&[][..]),
        meter: &mut Meter::default(),
        pos: 0,
        end: 0,
    };
    let mut rc = Range {
        input: &mut input,
        range: TOP + 1,
        code: TOP,
    };
    let mut p = 1024;
    assert_eq!(rc.bit(&mut p, 0).unwrap(), 1);
    assert_eq!((rc.code, rc.range, p), (TOP / 2, TOP / 2 + 1, 992));
    rc.range = TOP + 1;
    rc.code = TOP;
    assert_eq!(rc.split(None, 0).unwrap_err().to_string(), BAD);
}

#[test]
fn overlapping_matches_across_window_and_output_boundaries() {
    let mut input = Vec::new();
    for i in 0..300 {
        let width = 1 + i % 41;
        input.extend((0..273).map(|n| (i + n % width) as u8));
    }
    let mut opt = Options {
        threads: 1,
        format: Format::Raw,
        ..Options::default()
    };
    opt.search.dict = 4103;
    let mut frame = vec![];
    encode(input.as_slice(), &mut frame, opt).unwrap();
    for single in [true, false] {
        let mut out = vec![];
        let mut meter = Meter::default();
        opt.single = single;
        decode(frame.as_slice(), &mut out, opt, &mut meter).unwrap();
        assert!(out == input);
        // Multi-stream mode also charges the trailing EOF probe.
        let bytes = (frame.len() + input.len()) as u64;
        assert_eq!(meter.steps, bytes + u64::from(!single));
    }
}

#[test]
fn dictionary_reset_preserves_pending_output() {
    let packets = [1, 0, 1, 0xff, 0x00, 1, 0, 0, 0x80, 0];
    let opt = Options {
        format: Format::Raw,
        ..Options::default()
    };
    let mut out = vec![];
    decode(&packets[..], &mut out, opt, &mut Meter::default()).unwrap();
    assert_eq!(out, [0xff, 0x00, 0x80]);
}

// A reset puts the earlier bytes out of reach, so the next packets reuse
// their space. The delta, the check, and the total run on.
#[test]
fn dictionary_resets_reuse_the_history() {
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 1000 / 7) as u8).collect();
    let opt = Options {
        format: Format::Raw,
        threads: 1,
        ..Options::default()
    };
    let mut frame = vec![];
    encode(data.as_slice(), &mut frame, opt).unwrap();
    assert_eq!(frame.pop(), Some(0));
    let mut lengths = vec![];
    for count in [1, 40] {
        let mut packets = frame.repeat(count);
        packets.push(0);
        let mut input = Input {
            r: BufReader::new(packets.as_slice()),
            meter: &mut Meter::default(),
            pos: 0,
            end: usize::MAX,
        };
        let mut out = vec![];
        let mut window =
            Window::new(&mut out, 64 * MIB, usize::MAX, 1, vec![Filter::Delta(1)]).unwrap();
        window.chunks(&mut input).unwrap();
        window.flush().unwrap();
        lengths.push(window.history.len());
        let (total, sum) = (window.total, window.check.bytes().unwrap());
        let mut last = 0u8;
        let expected: Vec<u8> = (data.repeat(count).iter())
            .map(|b| {
                last = last.wrapping_add(*b);
                last
            })
            .collect();
        assert!(out == expected);
        assert_eq!(total, expected.len() as u64);
        assert_eq!(sum, bu_crc::crc32(0, &expected).to_le_bytes());
    }
    assert_eq!(lengths[0], lengths[1]);
}

#[test]
fn stored_packet_wraps_and_releases_truncated_prefix() {
    // A stored packet can wrap the dictionary several times. Check the
    // history a subsequent compressed packet sees, including the seam.
    let bytes: Vec<u8> = (0..65536).map(|i| (i % 251) as u8).collect();
    let mut packet = vec![1, 255, 255];
    packet.extend_from_slice(&bytes);
    packet.push(0);
    for n in [bytes.len(), 32769] {
        let complete = n == bytes.len();
        let end = 3 + n + usize::from(complete);
        let mut input = Input {
            r: BufReader::with_capacity(509, &packet[..end]),
            meter: &mut Meter::default(),
            pos: 0,
            end: usize::MAX,
        };
        let mut out = vec![];
        let mut window = Window::new(&mut out, 4103, 2 * MIB, 0, vec![]).unwrap();
        let result = window.chunks(&mut input);
        if complete {
            result.unwrap();
        } else {
            assert_eq!(result.unwrap_err().to_string(), EOF);
        }
        for d in 1..=4103 {
            assert_eq!(window.get(d).unwrap(), bytes[n - d]);
        }
        window.flush().unwrap();
        assert_eq!(out, bytes[..n]);
        assert_eq!(input.meter.steps, (4 + n + bytes.len()) as u64);
    }
}

// With an input buffer below its lookahead the burst loop declines, so
// the checked path decodes the whole stream.
#[test]
fn bursts_agree_with_checked_tokens() {
    let mut data = vec![];
    let mut x = 1u32;
    for i in 0..2500usize {
        x = x.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
        match x >> 29 {
            0..=2 => data.push((x >> 8) as u8),
            3 => data.extend_from_slice(&(i as u32 / 3).to_le_bytes()),
            kind => {
                // Periods 1 to 40, recent repeats, and reach past one wrap.
                let reach = [40, 300, 4000, 70000][kind as usize - 4];
                let d = 1 + (x >> 8) as usize % reach;
                for _ in 0..2 + (x >> 4) as usize % 300 {
                    data.push(data.len().checked_sub(d).map_or(7, |k| data[k]));
                }
            }
        }
    }
    let base = Options {
        format: Format::Raw,
        threads: 1,
        memory: usize::MAX,
        ..Options::default()
    };
    for (lzma1, prop, dict, delta) in [
        (false, 93, 4096, None),
        (false, 2 * 45 + 2 * 9 + 2, 1 << 16, Some(Filter::Delta(3))),
        (true, 4 * 45 + 4 * 9, 4097, None),
    ] {
        let mut opt = Options {
            lzma1,
            prop,
            filters: [delta, None, None],
            ..base
        };
        opt.search.dict = dict;
        let mut frame = vec![];
        encode(data.as_slice(), &mut frame, opt).unwrap();
        let run = |frame: &[u8], capacity, limit| {
            let mut out = vec![];
            let mut meter = Meter::new(limit);
            let mut input = Input {
                r: BufReader::with_capacity(capacity, frame),
                meter: &mut meter,
                pos: 0,
                end: usize::MAX,
            };
            let result = raw(&mut input, &mut out, opt).map_err(|e| e.to_string());
            (result, out, meter.steps)
        };
        let whole = run(&frame, 8192, u64::MAX);
        assert_eq!(whole.0, Ok(()));
        assert!(whole.1 == data);
        assert!(whole == run(&frame, 16, u64::MAX));
        let half = whole.2 / 2;
        assert!(run(&frame, 8192, half) == run(&frame, 16, half));
        for k in 1..60 {
            let at = k * frame.len() / 60;
            assert!(run(&frame[..at], 8192, u64::MAX) == run(&frame[..at], 16, u64::MAX));
            let mut bad = frame.clone();
            bad[at] ^= 1 << (k % 8);
            assert!(run(&bad, 8192, u64::MAX) == run(&bad, 16, u64::MAX), "{at}");
        }
    }
}
