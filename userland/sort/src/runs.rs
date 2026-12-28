use super::{
    failure,
    key::{Lead, Line, Order},
};
use bu_bytes::{copy, replace};
use bu_collate::find;
use bu_sys::ScratchFile;
use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::ops::Range;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;

/// Rows in order, in a file.
struct Run {
    file: ScratchFile,
    longest: Longest,
}
/// The lengths of the longest row, and of the longest key that is stored.
#[derive(Clone, Copy, Default)]
struct Longest {
    line: usize,
    key: usize,
}
impl Longest {
    fn max(self, other: Self) -> Self {
        Self {
            line: self.line.max(other.line),
            key: self.key.max(other.key),
        }
    }
}
pub fn exhausted() -> io::Error {
    io::Error::other("memory exhausted")
}
fn buffer(size: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| exhausted())?;
    Ok(bytes)
}

/// The same, with a use for all of it from the start.
fn room(size: usize) -> io::Result<Vec<u8>> {
    let mut bytes = buffer(size)?;
    bytes.resize(size, 0);
    Ok(bytes)
}

/// Room for any row of a run. A merge gets all of its memory before it
/// writes, so without enough of it a file of -o stays as it was.
#[derive(Default)]
struct Held {
    line: Vec<u8>,
    keys: Vec<u8>,
    lead: Lead,
}
impl Held {
    fn new(longest: Longest) -> io::Result<Self> {
        Ok(Self {
            line: buffer(longest.line + 1)?,
            keys: buffer(longest.key)?,
            lead: Lead::default(),
        })
    }
    fn copy(&mut self, other: &Self) {
        self.line.clone_from(&other.line);
        self.keys.clone_from(&other.keys);
        self.lead.clone_from(&other.lead);
    }
    fn item(&self, stored: bool) -> Line<'_> {
        let from = if stored { &self.keys } else { &self.line };
        Line {
            text: &self.line,
            key: &from[self.lead.span.clone()],
            whole: self.lead.whole,
        }
    }
    fn cmp(&self, other: &Self, order: &Order, stored: bool) -> Ordering {
        self.lead
            .rank
            .cmp(&other.lead.rank)
            .then_with(|| order.settle(self.item(stored), other.item(stored)))
    }
}

/// Rows one at a time.
pub struct Reader {
    stream: Box<dyn BufRead>,
    child: Option<Child>,
    /// The operand that is read, for messages.
    name: Option<OsString>,
    held: Held,
    /// Whether a row is held. The input ended otherwise.
    live: bool,
    /// A terminal gives more after its end, so that is met once.
    ended: bool,
}
impl Reader {
    fn new(stream: Box<dyn BufRead>) -> Self {
        Self {
            stream,
            child: None,
            name: None,
            held: Held::default(),
            live: false,
            ended: false,
        }
    }
    /// Read a row. This takes no memory for one that is no longer than those
    /// that the reader has room for.
    fn next(&mut self, end: u8, order: &Order) -> io::Result<()> {
        let held = &mut self.held;
        self.live = false;
        while !self.ended {
            let ready = match self.stream.fill_buf() {
                Ok(ready) => ready,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(match &self.name {
                        Some(name) => failure("read", name, e),
                        None => temporary("cannot read", e),
                    });
                }
            };
            if ready.is_empty() {
                self.ended = true;
                break;
            }
            let found = find(ready, end);
            let part = &ready[..found.unwrap_or(ready.len())];
            if !std::mem::replace(&mut self.live, true) {
                let more = part.len().saturating_sub(held.line.len());
                held.line.try_reserve(more).map_err(|_| exhausted())?;
                replace(&mut held.line, part);
            } else {
                held.line.try_reserve(part.len()).map_err(|_| exhausted())?;
                held.line.extend_from_slice(part);
            }
            let used = part.len() + usize::from(found.is_some());
            self.stream.consume(used);
            if found.is_some() {
                break;
            }
        }
        if self.live {
            held.keys.clear();
            // The rows of a run went through here, so there is room for their keys.
            if self.name.is_some() {
                let room = held.keys.try_reserve(order.room(held.line.len()));
                room.map_err(|_| exhausted())?;
            }
            held.lead = order.load(&held.line, &mut held.keys);
        } else if let Some(c) = self.child.take() {
            finish(c)?
        }
        Ok(())
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            self.stream = Box::new(io::empty());
            let _ = c.wait();
        }
    }
}
fn temporary(problem: &str, e: io::Error) -> io::Error {
    if e.raw_os_error().is_none() {
        return e;
    }
    let reason = bu_diag::file_error(&e);
    io::Error::other(format!("{problem} temporary file: {reason}"))
}
fn cannot_run(program: &OsStr, e: &io::Error) -> io::Error {
    let (program, reason) = (bu_quote::diagnostic(program), bu_diag::file_error(e));
    io::Error::other(format!(
        "couldn't execute compress program {program}: {reason}"
    ))
}
fn finish(mut child: Child) -> io::Result<()> {
    if !child.wait()?.success() {
        return Err(io::Error::other("temporary file compressor failed"));
    }
    Ok(())
}

pub struct Storage {
    pub dirs: Vec<PathBuf>,
    pub compressor: Option<std::ffi::OsString>,
    pub fan: usize,
    pub end: u8,
    serial: usize,
    levels: Vec<Vec<Run>>,
}
impl Default for Storage {
    fn default() -> Self {
        Self {
            dirs: vec![],
            compressor: None,
            fan: 16,
            end: b'\n',
            serial: 0,
            levels: vec![],
        }
    }
}
impl Storage {
    fn open(&self, r: &Run, order: &Order) -> io::Result<Reader> {
        let file = File::open(r.file.path())?;
        let mut reader = if let Some(cmd) = &self.compressor {
            let mut child = Command::new(cmd)
                .arg("-d")
                .stdin(file)
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|e| cannot_run(cmd, &e))?;
            let stdout = child.stdout.take().unwrap();
            let mut reader = Reader::new(Box::new(BufReader::new(stdout)));
            reader.child = Some(child);
            reader
        } else {
            Reader::new(Box::new(BufReader::with_capacity(BLOCK / 4, file)))
        };
        reader.held = Held::new(r.longest)?;
        reader.next(self.end, order)?;
        Ok(reader)
    }
    fn scratch(&mut self) -> io::Result<(ScratchFile, File)> {
        let dir = &self.dirs[self.serial % self.dirs.len()];
        let mut bytes = [0; 8];
        if !matches!(bu_sys::random_bytes(&mut bytes), Ok(8)) {
            return Err(io::Error::other("cannot obtain random bytes"));
        }
        let path = dir.join(format!(
            "sort-{:016x}-{}",
            u64::from_ne_bytes(bytes),
            self.serial
        ));
        self.serial += 1;
        ScratchFile::create(path).map_err(|e| {
            let dir = bu_quote::diagnostic(dir.as_os_str());
            let reason = bu_diag::file_error(&e);
            io::Error::other(format!("cannot create temporary file in {dir}: {reason}"))
        })
    }
    fn create(
        &mut self,
        write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<ScratchFile> {
        let (run, f) = self.scratch()?;
        if let Some(cmd) = &self.compressor {
            let mut child = Command::new(cmd)
                .stdin(Stdio::piped())
                .stdout(f.try_clone()?)
                .spawn()
                .map_err(|e| cannot_run(cmd, &e))?;
            bu_sys::ignore_sigpipe()?;
            let result = bu_io::buffered(child.stdin.take().unwrap(), |w| write(w));
            let status = finish(child);
            bu_sys::default_sigpipe()?;
            result.map_err(|e| {
                io::Error::other(format!("write failed: {}", bu_diag::file_error(&e)))
            })?;
            status?;
        } else {
            let written = bu_io::buffered(&f, |w| write(w));
            written.map_err(|e| temporary("cannot write", e))?
        }
        settled(f)?;
        Ok(run)
    }
    fn readers(&self, runs: &[Run], order: &Order) -> io::Result<Vec<Reader>> {
        runs.iter().map(|r| self.open(r, order)).collect()
    }
    fn combine(&mut self, runs: Vec<Run>, order: &Order) -> io::Result<Run> {
        let longest = longest(&runs);
        let inputs = self.readers(&runs, order)?;
        let merge = Merge::new(inputs, longest, self.end, order)?;
        let file = self.create(|out| merge.run(out, false))?;
        Ok(Run { file, longest })
    }
    // Each level holds fewer than fan adjacent runs. Higher levels are older.
    // Even with a one-byte limit, neither the open set nor the path list grows linearly.
    pub fn spill(&mut self, rows: &mut Rows, order: &Order, presorted: bool) -> io::Result<()> {
        let write = rows.prepare(order, presorted, false)?;
        let mut run = Run {
            file: self.create(write)?,
            longest: rows.longest,
        };
        rows.clear();
        for level in 0.. {
            if level == self.levels.len() {
                self.levels.push(vec![])
            }
            self.levels[level].push(run);
            if self.levels[level].len() < self.fan {
                break;
            }
            let full = std::mem::take(&mut self.levels[level]);
            run = self.combine(full, order)?;
        }
        Ok(())
    }
    /// Merge ordered files as they are read. The output begins before they end.
    pub fn direct<'a>(
        &self,
        files: Vec<(OsString, Box<dyn BufRead>)>,
        order: &'a Order,
    ) -> io::Result<impl FnOnce(&mut dyn Write) -> io::Result<()> + 'a> {
        let mut inputs = Vec::new();
        for (name, stream) in files {
            let mut input = Reader::new(stream);
            input.name = Some(name);
            input.next(self.end, order)?;
            inputs.push(input);
        }
        let merge = Merge::new(inputs, Longest::default(), self.end, order)?;
        Ok(move |out: &mut dyn Write| merge.run(out, true))
    }
    /// Have the whole result in a scratch file before the output begins.
    pub fn whole(
        &mut self,
        send: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<Whole<File>> {
        let block = buffer(BLOCK)?;
        // It is read once and at once, so it is not worth a compressor.
        let (scratch, file) = self.scratch()?;
        let written = bu_io::buffered(&file, |out| send(out));
        written.map_err(|e| temporary("cannot write", e))?;
        settled(file)?;
        let text = File::open(scratch.path()).map_err(|e| temporary("cannot read", e))?;
        Ok(Whole {
            scratch,
            text,
            block,
        })
    }
    pub fn spilled(&self) -> bool {
        !self.levels.is_empty()
    }
    pub fn prepare<'a>(
        &mut self,
        order: &'a Order,
    ) -> io::Result<impl FnOnce(&mut dyn Write) -> io::Result<()> + 'a> {
        let mut batch = vec![];
        for run in std::mem::take(&mut self.levels).into_iter().rev().flatten() {
            if batch.len() == self.fan {
                let one = self.combine(batch, order)?;
                batch = vec![one]
            }
            batch.push(run);
        }
        // The open descriptors keep the data alive. Drop the names before
        // writing stdout, where a closed pipe can terminate the process.
        let inputs = self.readers(&batch, order)?;
        let merge = Merge::new(inputs, longest(&batch), self.end, order)?;
        Ok(move |out: &mut dyn Write| merge.run(out, true))
    }
}
/// The result, before it goes over what a file held. That can be the only copy of its rows.
pub struct Whole<R> {
    scratch: ScratchFile,
    text: R,
    block: Vec<u8>,
}
impl<R: Read> Whole<R> {
    /// Put the result in the place of what the file held. The file has neither until that is
    /// done, so after any error the scratch file stays. `size` is how much was written.
    pub fn replace(mut self, mut file: File, size: &mut usize) -> io::Result<()> {
        *size = 0;
        let copy = || {
            loop {
                let mut part = (&mut self.text).take(BLOCK as u64);
                let part = part.read_to_end(&mut self.block);
                part.map_err(|e| temporary("cannot read", e))?;
                if self.block.is_empty() {
                    break;
                }
                *size += self.block.len();
                file.write_all(&self.block)?;
                self.block.clear();
            }
            file.set_len(*size as u64)?;
            bu_sys::server::close_checked(file)
        };
        copy().or_else(|e| {
            let name = bu_quote::diagnostic(self.scratch.path());
            self.scratch.keep()?;
            bu_sys::eprintln!("sort: the whole result is in {name}");
            Err(e)
        })
    }
}

/// Close a scratch file. Some file systems tell only then that a write failed, and what is there
/// would pass for all of it.
fn settled(file: File) -> io::Result<()> {
    bu_sys::server::close_checked(file).map_err(|e| temporary("cannot write", e))
}

fn longest(runs: &[Run]) -> Longest {
    runs.iter()
        .fold(Longest::default(), |longest, run| longest.max(run.longest))
}

/// The bytes that are read or written at a time.
const BLOCK: usize = 1 << 16;
/// Lines on their way out.
struct Block<'a> {
    /// The room for lines, and how much of it is taken.
    room: Vec<u8>,
    len: usize,
    out: &'a mut dyn Write,
}
impl Block<'_> {
    fn flush(&mut self) -> io::Result<()> {
        self.out.write_all(&self.room[..self.len])?;
        self.len = 0;
        Ok(())
    }
    fn line(&mut self, line: &[u8], end: u8) -> io::Result<()> {
        if self.room.len() - self.len <= line.len() {
            self.flush()?;
            if self.room.len() <= line.len() {
                self.out.write_all(line)?;
                return self.out.write_all(&[end]);
            }
        }
        let after = self.len + line.len();
        copy(&mut self.room[self.len..after], line);
        self.room[after] = end;
        self.len = after + 1;
        Ok(())
    }
}

/// Which of some ordered inputs has the next row: the loser of each pair of
/// inputs, of their winners, and so on. The first place has the winner of all.
struct Tournament(Vec<usize>);
impl Tournament {
    fn new(inputs: usize, before: impl Fn(usize, usize) -> bool) -> Self {
        // Both halves of the places below a node decide who loses at it.
        fn play(
            losers: &mut [usize],
            node: usize,
            before: &impl Fn(usize, usize) -> bool,
        ) -> usize {
            let count = losers.len();
            if node >= count {
                return node - count;
            }
            let a = play(losers, 2 * node, before);
            let b = play(losers, 2 * node + 1, before);
            let (winner, loser) = if before(a, b) { (a, b) } else { (b, a) };
            losers[node] = loser;
            winner
        }
        let mut losers = vec![0; inputs];
        if inputs > 1 {
            losers[0] = play(&mut losers, 1, &before);
        }
        Self(losers)
    }
    fn winner(&self) -> usize {
        self.0[0]
    }
    /// The winner has another row. See what it loses to now.
    fn replay(&mut self, before: impl Fn(usize, usize) -> bool) {
        let mut winner = self.0[0];
        let mut node = (winner + self.0.len()) / 2;
        while node != 0 {
            if before(self.0[node], winner) {
                std::mem::swap(&mut self.0[node], &mut winner);
            }
            node /= 2;
        }
        self.0[0] = winner;
    }
}

/// Runs that become one.
struct Merge<'a> {
    readers: Vec<Reader>,
    /// The last row that was written, for -u.
    last: Held,
    any: bool,
    room: Vec<u8>,
    end: u8,
    order: &'a Order,
}
impl<'a> Merge<'a> {
    fn new(readers: Vec<Reader>, longest: Longest, end: u8, order: &'a Order) -> io::Result<Self> {
        Ok(Self {
            last: Held::new(if order.unique {
                longest
            } else {
                Longest::default()
            })?,
            any: false,
            room: room(BLOCK)?,
            readers,
            end,
            order,
        })
    }
    fn run(mut self, out: &mut dyn Write, final_pass: bool) -> io::Result<()> {
        let (order, end) = (self.order, self.end);
        let stored = order.stored();
        let mut out = Block {
            room: self.room,
            len: 0,
            out,
        };
        // Inputs with equal rows go in the order of the inputs.
        fn before(readers: &[Reader], a: usize, b: usize, order: &Order, stored: bool) -> bool {
            let (x, y) = (&readers[a], &readers[b]);
            match (x.live, y.live) {
                (true, true) => x.held.cmp(&y.held, order, stored).then(a.cmp(&b)).is_lt(),
                (live, _) => live,
            }
        }
        if self.readers.is_empty() {
            return Ok(());
        }
        let mut next = Tournament::new(self.readers.len(), |a, b| {
            before(&self.readers, a, b, order, stored)
        });
        while self.readers[next.winner()].live {
            let reader = &mut self.readers[next.winner()];
            let held = &mut reader.held;
            if !self.any || !order.unique || self.last.cmp(held, order, stored).is_ne() {
                if final_pass && order.debug {
                    out.flush()?;
                    order.annotate(out.out, &held.line)?;
                } else {
                    out.line(&held.line, end)?;
                }
                if order.unique {
                    self.last.copy(held);
                    self.any = true;
                }
            }
            reader.next(end, order)?;
            next.replay(|a, b| before(&self.readers, a, b, order, stored));
        }
        out.flush()
    }
}

struct Row {
    rank: u64,
    /// Where the row is in the text.
    line: Range<usize>,
    /// Where its first key is, and in the top bit whether the rank has all of it.
    key: Range<usize>,
}
const WHOLE: usize = 1 << (usize::BITS - 1);

/// What a read added to the rows.
pub enum Step {
    /// The input ended.
    End,
    /// The rows take what they can. There is more to read.
    Full,
}
/// The most lists of sorted rows that become one, and so the most threads.
const MOST: usize = 64;
/// The rows that are worth a thread.
const SHARE: usize = if cfg!(test) { 1 << 8 } else { 1 << 14 };
/// Memory that stays free for all that has no way to do without it.
const SPARE: usize = 1 << 19;

/// Rows held in memory. The text of all of them is in one block.
#[derive(Default)]
pub struct Rows {
    text: Vec<u8>,
    /// Where the text of whole rows ends.
    end: usize,
    /// How far there is no end of a row after that.
    seen: usize,
    ended: bool,
    /// First keys that differ from what is in the text.
    keys: Vec<u8>,
    rows: Vec<Row>,
    /// The places of the rows in order, when several threads found it.
    places: Vec<u32>,
    longest: Longest,
    /// There was no more memory once. Make do with what there is.
    fixed: bool,
    threads: usize,
    delimiter: u8,
}
impl Rows {
    pub fn new(threads: usize, delimiter: u8) -> Self {
        Self {
            threads,
            delimiter,
            ..Self::default()
        }
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    /// The memory that the rows need until they are written.
    fn size(&self) -> usize {
        let row = std::mem::size_of::<Row>() + std::mem::size_of::<u32>();
        self.end + self.keys.len() + self.rows.len() * row
    }
    /// Have room for more elements.
    fn grow<T>(list: &mut Vec<T>, more: usize, fixed: &mut bool, first: bool) -> bool {
        if list.capacity() - list.len() >= more {
            return true;
        }
        if *fixed && !first {
            return false;
        }
        let mut spare = Vec::<u8>::new();
        *fixed |= spare.try_reserve_exact(SPARE).is_err()
            || list.try_reserve(more).is_err() && (!first || list.try_reserve_exact(more).is_err());
        list.capacity() - list.len() >= more
    }
    /// Read rows until they take `most` bytes, or until the input ends. After
    /// `Full`, spill the rows and call again.
    pub fn read(&mut self, input: &mut dyn Read, order: &Order, most: usize) -> io::Result<Step> {
        loop {
            if !self.split(order, most) {
                return Ok(Step::Full);
            }
            if std::mem::take(&mut self.ended) {
                return Ok(Step::End);
            }
            let block = (most / 16).clamp(1 << 12, 1 << 20);
            // One byte more is for the end of a last row that has none.
            let first = self.rows.is_empty();
            if !Self::grow(&mut self.text, block + 1, &mut self.fixed, first) {
                return Ok(Step::Full);
            }
            let n = input.take(block as u64).read_to_end(&mut self.text)?;
            if n < block {
                self.ended = true;
                if self.text.len() > self.end && self.text.last() != Some(&self.delimiter) {
                    self.text.push(self.delimiter);
                }
            }
        }
    }
    /// Find the rows in the text. False means that there is no room for all of them.
    fn split(&mut self, order: &Order, most: usize) -> bool {
        let stored = order.stored();
        while let Some(n) = find(&self.text[self.seen..], self.delimiter) {
            let line = self.end..self.seen + n;
            let first = self.rows.is_empty();
            if !first && self.size() >= most {
                return false;
            }
            // Input in order has many equal rows together. They share a key.
            let last = self.rows.last().filter(|_| stored);
            let same = last.filter(|last| self.text[last.line.clone()] == self.text[line.clone()]);
            if let Some(Row { rank, key, .. }) = same {
                let row = Row {
                    rank: *rank,
                    line,
                    key: key.clone(),
                };
                if !Self::grow(&mut self.rows, 1, &mut self.fixed, first) {
                    return false;
                }
                self.end = row.line.end + 1;
                self.seen = self.end;
                self.rows.push(row);
                continue;
            }
            let room = order.room(line.len());
            if !Self::grow(&mut self.keys, room, &mut self.fixed, first)
                || !Self::grow(&mut self.rows, 1, &mut self.fixed, first)
            {
                return false;
            }
            let at = self.keys.len();
            let lead = order.load(&self.text[line.clone()], &mut self.keys);
            let from = if stored { 0 } else { line.start };
            self.longest = self.longest.max(Longest {
                line: line.len(),
                key: self.keys.len() - at,
            });
            self.end = line.end + 1;
            self.seen = self.end;
            self.rows.push(Row {
                rank: lead.rank,
                line,
                key: from + lead.span.start
                    ..(from + lead.span.end) | if lead.whole { WHOLE } else { 0 },
            });
        }
        self.seen = self.text.len();
        true
    }
    /// Read rows as `read` does, but only until there are some, so that they
    /// do not wait for more input.
    fn ready(&mut self, input: &mut dyn BufRead, order: &Order) -> io::Result<Step> {
        loop {
            if !self.split(order, usize::MAX) {
                return Ok(Step::Full);
            }
            if std::mem::take(&mut self.ended) {
                return Ok(Step::End);
            }
            if !self.is_empty() {
                return Ok(Step::Full);
            }
            let bytes = match input.fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                bytes => bytes?,
            };
            // One byte more is for the end of a last row that has none.
            if !Self::grow(&mut self.text, bytes.len() + 1, &mut self.fixed, true) {
                return Ok(Step::Full);
            }
            self.text.extend_from_slice(bytes);
            let used = bytes.len();
            input.consume(used);
            if used == 0 {
                self.ended = true;
                if !self.text.is_empty() {
                    self.text.push(self.delimiter);
                }
            }
        }
    }
    /// The first row that is not in order, with its number.
    pub fn disorder(
        &mut self,
        input: &mut dyn BufRead,
        order: &Order,
    ) -> io::Result<Option<(usize, &[u8])>> {
        let stored = order.stored();
        let mut last = Held::default();
        let mut before = 0;
        loop {
            let step = self.ready(input, order)?;
            if let Some(first) = self.rows.first() {
                let sorter = Sorter::new(&self.text, &self.keys, order);
                let wrong = |cmp: Ordering| cmp.is_gt() || order.unique && cmp.is_eq();
                let first = sorter.held(first);
                let at = if before != 0 && wrong(last.cmp(&first, order, stored)) {
                    Some(0)
                } else {
                    let mut pairs = self.rows.windows(2);
                    pairs
                        .position(|pair| wrong(sorter.keys(&pair[0], &pair[1])))
                        .map(|i| i + 1)
                };
                if let Some(at) = at {
                    let line = self.rows[at].line.clone();
                    return Ok(Some((before + at + 1, &self.text[line])));
                }
                last = sorter.held(&self.rows[self.rows.len() - 1]);
                before += self.rows.len();
            }
            match step {
                Step::End => return Ok(None),
                Step::Full if self.is_empty() => return Err(exhausted()),
                Step::Full => self.clear(),
            }
        }
    }
    /// Drop the rows. Keep their memory, and the text that is no row yet.
    fn clear(&mut self) {
        self.text.drain(..self.end);
        self.seen -= self.end;
        self.end = 0;
        self.keys.clear();
        self.rows.clear();
        self.places.clear();
        self.longest = Longest::default();
    }
    /// Put the rows in order, and drop the ones that -u leaves out. What this
    /// returns writes them, and takes no more memory.
    pub fn prepare<'a>(
        &'a mut self,
        order: &'a Order,
        presorted: bool,
        final_pass: bool,
    ) -> io::Result<impl FnOnce(&mut dyn Write) -> io::Result<()> + 'a> {
        let room = room(BLOCK)?;
        let sorter = Sorter::new(&self.text, &self.keys, order);
        let count = self.rows.len();
        let threads = self.threads.min(count / SHARE).min(MOST);
        // A thread that starts without the memory for its stacks ends the process.
        let several = threads > 1
            && !presorted
            && u32::try_from(count).is_ok()
            && self.places.try_reserve_exact(count).is_ok()
            && buffer(SPARE * threads).is_ok();
        if several {
            sorter.share(&mut self.rows, &mut self.places, threads);
        } else {
            if !presorted {
                self.rows.sort_unstable_by(|a, b| sorter.cmp(a, b));
            }
            if order.unique {
                self.rows.dedup_by(|a, b| sorter.keys(a, b).is_eq())
            }
        }
        Ok(move |out: &mut dyn Write| {
            let mut out = Block { room, len: 0, out };
            let mut put = |row: &Row| {
                let line = &self.text[row.line.clone()];
                if final_pass && order.debug {
                    out.flush()?;
                    return order.annotate(out.out, line);
                }
                out.line(line, self.delimiter)
            };
            if self.places.is_empty() {
                self.rows.iter().try_for_each(put)?
            } else {
                let mut places = self.places.iter();
                places.try_for_each(|&i| put(&self.rows[i as usize]))?
            }
            out.flush()
        })
    }
}
/// Compares rows of one text.
struct Sorter<'a> {
    text: &'a [u8],
    keys: &'a [u8],
    order: &'a Order,
    /// Whether two ranks that hold all of their keys settle it.
    settled: bool,
}
impl<'a> Sorter<'a> {
    fn new(text: &'a [u8], keys: &'a [u8], order: &'a Order) -> Self {
        Self {
            text,
            keys: if order.stored() { keys } else { text },
            order,
            settled: order.settled(),
        }
    }
    /// A copy of a row.
    fn held(&self, row: &Row) -> Held {
        let mut held = Held::default();
        held.line.extend_from_slice(&self.text[row.line.clone()]);
        held.lead = self.order.load(&held.line, &mut held.keys);
        held
    }
    fn line(&self, row: &Row) -> Line<'_> {
        Line {
            text: &self.text[row.line.clone()],
            key: &self.keys[row.key.start..row.key.end & !WHOLE],
            whole: row.key.end & WHOLE != 0,
        }
    }
    fn keys(&self, a: &Row, b: &Row) -> Ordering {
        if a.rank != b.rank {
            a.rank.cmp(&b.rank)
        } else if self.settled && a.key.end & b.key.end & WHOLE != 0 {
            Ordering::Equal
        } else {
            self.order.settle(self.line(a), self.line(b))
        }
    }
    /// The place in the input settles ties, which keeps their order.
    fn cmp(&self, a: &Row, b: &Row) -> Ordering {
        self.keys(a, b).then(a.line.start.cmp(&b.line.start))
    }
    /// Sort in several threads: a part of the rows in each, and then a part
    /// of the result in each. No two rows are equal, so neither the parts nor
    /// the turns of the threads can change the result.
    fn share(&self, rows: &mut [Row], places: &mut Vec<u32>, threads: usize) {
        let part = rows.len().div_ceil(threads);
        work(threads, rows.chunks_mut(part), |rows: &mut [Row]| {
            rows.sort_unstable_by(|a, b| self.cmp(a, b))
        });
        let rows = &*rows;
        let lists: Vec<&[Row]> = rows.chunks(part).collect();
        // Rows at even steps through each list tell where to divide all of them.
        let step = part.div_ceil(threads * 8);
        let mut samples: Vec<&Row> = lists.iter().flat_map(|l| l.iter().step_by(step)).collect();
        samples.sort_unstable_by(|a, b| self.cmp(a, b));
        places.resize(rows.len(), 0);
        let mut left = &mut places[..];
        let mut starts = vec![0; lists.len()];
        let mut jobs = Vec::new();
        for i in 1..=threads {
            let ends: Vec<usize> = match samples.get(i * samples.len() / threads) {
                Some(to) => {
                    let below = |row: &Row| self.cmp(row, to).is_lt();
                    lists.iter().map(|l| l.partition_point(below)).collect()
                }
                None => lists.iter().map(|l| l.len()).collect(),
            };
            let spans: Vec<Range<usize>> = starts.iter().zip(&ends).map(|(a, b)| *a..*b).collect();
            let size = spans.iter().map(Range::len).sum();
            let (mine, rest) = left.split_at_mut(size);
            left = rest;
            starts = ends;
            jobs.push((spans, mine));
        }
        let counts: Vec<_> = jobs.iter().map(|(_, places)| places.len()).collect();
        let kept = Mutex::new(vec![0; jobs.len()]);
        work(
            threads,
            jobs.into_iter().enumerate(),
            |(i, (spans, places))| {
                let count = self.merge(&lists, part, &spans, places);
                if let Ok(mut kept) = kept.lock() {
                    kept[i] = count;
                }
            },
        );
        if !self.order.unique {
            return;
        }
        // Each part has one of each of its own keys. Its first can be the last before it.
        let kept = kept.into_inner().unwrap_or_default();
        let (mut from, mut to) = (0, 0);
        for (kept, count) in kept.into_iter().zip(counts) {
            let mut mine = from..from + kept;
            from += count;
            if to != 0 && !mine.is_empty() {
                let row = |at: usize| &rows[places[at] as usize];
                mine.start += usize::from(self.keys(row(to - 1), row(mine.start)).is_eq());
            }
            let count = mine.len();
            places.copy_within(mine, to);
            to += count;
        }
        places.truncate(to);
    }
    /// Merge a span of each list. Return how many places there are.
    fn merge(
        &self,
        lists: &[&[Row]],
        part: usize,
        spans: &[Range<usize>],
        places: &mut [u32],
    ) -> usize {
        let mut rest: Vec<&[Row]> = lists
            .iter()
            .zip(spans)
            .map(|(list, span)| &list[span.clone()])
            .collect();
        let before = |rest: &[&[Row]], a: usize, b: usize| match (rest[a].first(), rest[b].first())
        {
            (Some(a), Some(b)) => self.cmp(a, b).is_lt(),
            (a, _) => a.is_some(),
        };
        let mut next = Tournament::new(rest.len(), |a, b| before(&rest, a, b));
        let mut last = None;
        let mut count = 0;
        while let Some((row, others)) = rest[next.winner()].split_first() {
            let list = next.winner();
            if !self.order.unique || last.is_none_or(|last| self.keys(last, row).is_ne()) {
                let at = spans[list].end - others.len() - 1;
                places[count] = (list * part + at) as u32;
                count += 1;
                last = Some(row);
            }
            rest[list] = others;
            next.replay(|a, b| before(&rest, a, b));
        }
        count
    }
}
/// Do some jobs in at most this many threads. This one does all of them when
/// there can be no other.
fn work<T: Send>(threads: usize, jobs: impl Iterator<Item = T> + Send, job: impl Fn(T) + Sync) {
    let jobs = Mutex::new(jobs);
    let turn = || loop {
        let next = jobs.lock().map_or(None, |mut jobs| jobs.next());
        let Some(next) = next else { break };
        job(next)
    };
    thread::scope(|scope| {
        for _ in 1..threads {
            let thread = thread::Builder::new().stack_size(1 << 18);
            if thread.spawn_scoped(scope, turn).is_err() {
                break;
            }
        }
        turn()
    });
}

/// The error comes when a part of the only copy is overwritten, from the disk that the result
/// is on, or from the one that it goes to.
#[test]
fn an_error_on_either_side_leaves_the_whole_result() -> io::Result<()> {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::from_raw_os_error(bu_sys::errno::EIO))
        }
    }
    let dir = std::env::temp_dir().join(format!("sort-whole-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let result = (|| {
        let old = dir.join("rows");
        let rows = "row\n".repeat(BLOCK);
        let begin = |rows: &str| {
            std::fs::write(&old, rows)?;
            let mut store = Storage::default();
            store.dirs.push(dir.clone());
            store.whole(|out| out.write_all(rows.as_bytes()))
        };
        let kept = || -> io::Result<String> {
            let mut names = std::fs::read_dir(&dir)?.filter_map(|entry| Some(entry.ok()?.path()));
            let Some(name) = names.find(|name| *name != old) else {
                return Ok(String::new());
            };
            let text = std::fs::read_to_string(&name)?;
            std::fs::remove_file(name)?;
            Ok(text)
        };
        let mut size = 0;
        let whole = begin(&rows)?;
        let whole = Whole {
            scratch: whole.scratch,
            text: whole.text.take(2 * BLOCK as u64).chain(Broken),
            block: whole.block,
        };
        let file = File::options().write(true).open(&old)?;
        let error = whole.replace(file, &mut size);
        assert!(error.is_err_and(|e| e.to_string().starts_with("cannot read temporary file: ")));
        assert!(size == 2 * BLOCK && kept()? == rows);
        // A file that takes nothing. It is not read either, as it may not be readable.
        let error = begin(&rows)?.replace(File::open(&old)?, &mut size);
        assert!(error.is_err() && kept()? == rows);
        let file = File::options().write(true).open(&old)?;
        begin(&rows)?.replace(file, &mut size)?;
        assert!(kept()?.is_empty() && std::fs::read_to_string(&old)? == rows);
        Ok(())
    })();
    std::fs::remove_dir_all(dir)?;
    result
}

#[test]
fn any_number_of_threads_gives_one_result() {
    let mut state = 1u64;
    let mut next = |below: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) % below
    };
    let mut text = Vec::new();
    for _ in 0..5 * SHARE as u64 {
        writeln!(text, "{:02} A{}b {}", next(20), next(9), next(4)).unwrap();
    }
    let sort = |threads: usize, unique: bool, stable: bool, keys: &[&str], mode: Option<char>| {
        let mut order = Order {
            unique,
            stable,
            keys: keys
                .iter()
                .map(|key| super::key::Key::parse(key).unwrap())
                .collect(),
            ..Order::default()
        };
        order.flags.mode = mode;
        let mut rows = Rows::new(threads, b'\n');
        let step = rows.read(&mut &text[..], &order, usize::MAX).unwrap();
        assert!(matches!(step, Step::End));
        let mut out = Vec::new();
        rows.prepare(&order, false, true).unwrap()(&mut out).unwrap();
        assert_eq!(rows.places.is_empty(), threads == 1);
        out
    };
    for unique in [false, true] {
        for stable in [false, true] {
            for keys in [&[][..], &["1,1"], &["2,2f", "1,1nr"], &["3V"], &["1.2,1.2"]] {
                for mode in [None, Some('n'), Some('V')] {
                    let one = sort(1, unique, stable, keys, mode);
                    for threads in 2..=5 {
                        let more = sort(threads, unique, stable, keys, mode);
                        assert!(one == more, "{threads} {unique} {stable} {keys:?} {mode:?}");
                    }
                }
            }
        }
    }
}
