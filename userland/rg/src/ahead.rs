//! A large file, read and searched in parts by many threads, which find the lines with a match.
//! What is to be said of them is left to one thread, which gets the parts in their order.
use super::matcher::{Finder, Plan};
use bu_bytes::{count_byte, find_byte, find_last_byte};
use std::{
    collections::BTreeMap,
    fs::File,
    io,
    ops::Range,
    os::unix::fs::FileExt,
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
};

/// What is the fastest for a file of more than LONG bytes, and for any other: as many threads,
/// which take time to start and to wake, and as many bytes for a part, which fit into the cache of
/// a core.
const SHARES: [(usize, usize); 2] = [(8, 1 << 19), (4, 1 << 17)];
const LONG: u64 = 1 << 28;
/// No smaller file is worth the threads.
pub const LEAST: u64 = 1 << 23;

/// How many of at most MOST threads are for a file of this size, and how large its parts are.
pub fn share(size: u64, most: usize) -> (usize, usize) {
    let (threads, part) = SHARES[usize::from(size <= LONG)];
    (threads.min(most), part)
}

/// What is to be known of the lines.
#[derive(Debug, Clone, Copy)]
pub struct Want {
    /// What ends one.
    pub end: u8,
    /// How many there are before each match.
    pub rows: bool,
    /// Only how many have a match.
    pub count: bool,
    /// Where the text starts in the file, and as many bytes are a part.
    pub start: u64,
    pub part: usize,
}

/// A line with a match, with what ends it, and how many lines of the part are before it.
pub struct Hit {
    pub line: Range<usize>,
    pub row: usize,
}

/// Bytes of the file, and what was found in the whole lines of them.
#[derive(Default)]
pub struct Part {
    pub data: Vec<u8>,
    pub len: usize,
    /// The whole lines, behind the end of a line that starts in a part before.
    pub whole: Range<usize>,
    pub hits: Vec<Hit>,
    /// What went wrong in a line behind these, after which nothing was looked for.
    pub error: Option<String>,
    /// How many whole lines there are, and how many of them have a match.
    pub rows: usize,
    pub count: Option<usize>,
}

impl Part {
    fn read(&mut self, file: &File, size: usize, at: u64) -> io::Result<()> {
        if self.data.len() != size {
            // New memory is zero without a write to it.
            self.data = vec![0; size];
        }
        self.len = read_at(file, &mut self.data, at)?;
        Ok(())
    }

    fn search(&mut self, finder: &Finder, want: Want) -> Result<(), String> {
        let end = want.end;
        self.hits.clear();
        (self.rows, self.count, self.error) = (0, None, None);
        let data = &self.data[..self.len];
        self.whole = match (find_byte(data, end), find_last_byte(data, end)) {
            (Some(first), Some(last)) => first + 1..last + 1,
            _ => 0..0,
        };
        let block = &data[..self.whole.end];
        let mut at = self.whole.start;
        if at == block.len() {
            return Ok(());
        }
        if want.count {
            self.count = finder.count(&block[at..])?;
            if self.count.is_some() {
                return Ok(());
            }
        }
        let mut counted = at;
        let mut rows = |upto: usize| {
            if want.rows {
                self.rows += count_byte(&block[counted..upto], end);
                counted = upto;
            }
            self.rows
        };
        while at < block.len() {
            let line = match finder.line(block, at) {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(error) => {
                    self.error = Some(error);
                    break;
                }
            };
            at = line.end + 1;
            self.hits.push(Hit {
                row: rows(line.start),
                line: line.start..at,
            });
        }
        rows(block.len());
        Ok(())
    }
}

/// Read FILE from START on into BUFFER by many threads. How many bytes there are is told: fewer than
/// the file has where something went wrong, which reading on from there will find again. None count
/// where another program wrote to it meanwhile, as parts from before and after that are no text.
pub fn fill(file: &File, start: u64, threads: usize, buffer: &mut Vec<u8>) -> usize {
    let looks = || file.metadata().map(|data| (data.len(), data.modified().ok())).ok();
    let before = looks();
    let length = before.map_or(0, |(length, _)| length.saturating_sub(start));
    let length = usize::try_from(length).unwrap_or(usize::MAX);
    // New memory is zero without a write to it, and one that is not to be had is no reason to end.
    if Vec::<u8>::new().try_reserve_exact(length).is_err() {
        return 0;
    }
    *buffer = vec![0; length];
    let size = length.div_ceil(share(length as u64, threads).0);
    let filled = std::thread::scope(|scope| {
        let parts = buffer.chunks_mut(size).enumerate().map(|(i, part)| {
            let full = part.len();
            let at = start + (i * size) as u64;
            let read = move || read_at(file, part, at).unwrap_or(0);
            (full, std::thread::Builder::new().spawn_scoped(scope, read))
        });
        // Only what is there without a gap counts.
        let mut filled = 0;
        let mut gap = false;
        for (full, thread) in parts.collect::<Vec<_>>() {
            let read = thread.map_or(0, |thread| thread.join().unwrap_or(0));
            filled += if gap { 0 } else { read };
            gap |= read < full;
        }
        filled
    });
    if looks() == before { filled } else { 0 }
}

/// Fill PART with what is in FILE from AT on, if that is enough.
fn read_at(file: &File, part: &mut [u8], at: u64) -> io::Result<usize> {
    let mut len = 0;
    while len < part.len() {
        match file.read_at(&mut part[len..], at + len as u64) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(len)
}

#[derive(Default)]
struct State {
    done: BTreeMap<u64, Result<Part, String>>,
    /// Parts that can be filled again.
    free: Vec<Part>,
    /// The next part to read, and the next one to be taken.
    next: u64,
    taken: u64,
    stop: bool,
    /// How many threads wait for room, and whether the one that takes the parts waits for one.
    idle: usize,
    waits: bool,
}

#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    ready: Condvar,
    room: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self, file: &File, finder: Result<Finder, String>, want: Want, most: u64) {
        let mut state = self.lock();
        loop {
            while !state.stop && state.next >= state.taken + most {
                state.idle += 1;
                state = self.room.wait(state).unwrap_or_else(PoisonError::into_inner);
                state.idle -= 1;
            }
            if state.stop {
                return;
            }
            state = self.one(state, file, &finder, want);
        }
    }

    /// Read and search the next part.
    fn one<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        file: &File,
        finder: &Result<Finder, String>,
        want: Want,
    ) -> MutexGuard<'a, State> {
        let index = state.next;
        state.next += 1;
        let mut part = state.free.pop().unwrap_or_default();
        drop(state);
        let at = want.start + index * want.part as u64;
        let done = part.read(file, want.part, at).map_err(|error| super::reason(&error));
        let done = done.and_then(|()| part.search(finder.as_ref().map_err(Clone::clone)?, want));
        state = self.lock();
        state.done.insert(index, done.map(|()| part));
        if index == state.taken && state.waits {
            self.ready.notify_one();
        }
        state
    }

    fn stop(&self) {
        self.lock().stop = true;
        self.room.notify_all();
    }
}

/// Give the parts of FILE to TAKE, with where they are in the text, until it says that it is
/// enough. The last one is not full. How many bytes were given is told.
pub fn search(
    file: &File,
    plan: &Plan,
    want: Want,
    threads: usize,
    mut take: impl FnMut(u64, &Part) -> Result<bool, String>,
) -> Result<Option<u64>, String> {
    let queue = Queue::default();
    let most = threads as u64 * 2;
    std::thread::scope(|scope| {
        let work = || queue.work(file, plan.finder(), want, most);
        let start = |_: &usize| std::thread::Builder::new().spawn_scoped(scope, work).is_ok();
        if (1..threads).take_while(start).count() == 0 {
            return Ok(None);
        }
        let mut result = Ok(None);
        let mut given = 0;
        let own = std::cell::OnceCell::new();
        for index in 0.. {
            let mut state = queue.lock();
            let part = loop {
                if let Some(part) = state.done.remove(&index) {
                    break part;
                }
                if state.next < state.taken + most {
                    // To read one is better than to wait for the others.
                    state = queue.one(state, file, own.get_or_init(|| plan.finder()), want);
                    continue;
                }
                state.waits = true;
                state = queue.ready.wait(state).unwrap_or_else(PoisonError::into_inner);
                state.waits = false;
            };
            state.taken = index + 1;
            let idle = state.idle > 0;
            drop(state);
            if idle {
                queue.room.notify_one();
            }
            let more = part.and_then(|part| {
                let more = take(index * want.part as u64, &part)?;
                let last = part.len < want.part;
                given += part.len as u64;
                queue.lock().free.push(part);
                Ok(more && !last)
            });
            match more {
                Ok(true) => {}
                Ok(false) => {
                    result = Ok(Some(given));
                    break;
                }
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        queue.stop();
        result
    })
}
