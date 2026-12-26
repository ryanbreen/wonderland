//! Write a large output in a thread of its own, while this one goes on.
use std::io::{self, Write};
use std::mem;
use std::sync::{mpsc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{Builder, Scope};
use std::time::{Duration, Instant};

/// A thread is worth its start, and a copy of all that it writes, when writing took this long
/// for the first megabyte or two. To a file it does. To /dev/null it never will.
const LONG: Duration = Duration::from_micros(200);
const LARGE: usize = 1 << 20;
/// How much can wait to be written.
const MOST: usize = 512 << 10;

#[derive(Default)]
struct State {
    /// What the thread takes next, all at once.
    waiting: Vec<u8>,
    /// Whether the thread has taken something that it has not written yet.
    busy: bool,
    ended: bool,
    error: Option<io::Error>,
}
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        let state = self.changed.wait(state);
        state.unwrap_or_else(PoisonError::into_inner)
    }
    /// Write what comes, until no more will.
    fn write(&self, out: &mut impl Write) {
        let mut data = Vec::new();
        let mut state = self.lock();
        loop {
            while state.waiting.is_empty() {
                if state.ended {
                    return;
                }
                state = self.wait(state);
            }
            data.clear();
            mem::swap(&mut data, &mut state.waiting);
            // After an error, the rest is dropped.
            let fine = state.error.is_none();
            state.busy = true;
            drop(state);
            self.changed.notify_all();
            let done = if fine { out.write_all(&data) } else { Ok(()) };
            state = self.lock();
            state.busy = false;
            if let Err(e) = done {
                state.error = Some(e);
            }
            self.changed.notify_all();
        }
    }
}

/// The output for the caller. An error can come one write later.
pub struct Behind<'scope, 'env, W> {
    scope: &'scope Scope<'scope, 'env>,
    shared: &'scope Shared,
    /// The output itself, until the thread has it.
    out: Option<&'scope mut W>,
    /// The bytes and the time before there is a thread.
    written: usize,
    spent: Duration,
}
impl<W: Write + Send> Behind<'_, '_, W> {
    /// Give the output to a thread, or keep it if there can be none.
    fn start(&mut self) {
        let (give, take) = mpsc::channel::<&mut W>();
        let shared = self.shared;
        let work = move || {
            if let Ok(out) = take.recv() {
                shared.write(out);
            }
        };
        self.spent = Duration::ZERO;
        if Builder::new().spawn_scoped(self.scope, work).is_ok() {
            if let Some(out) = self.out.take() {
                let _ = give.send(out);
            }
        }
    }
}
impl<W: Write + Send> Write for Behind<'_, '_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.written >= LARGE && self.spent >= LONG {
            self.start();
        }
        if let Some(out) = &mut self.out {
            let start = Instant::now();
            let n = out.write(data)?;
            self.spent += start.elapsed();
            self.written += n;
            return Ok(n);
        }
        let mut state = self.shared.lock();
        while state.waiting.len() >= MOST {
            state = self.shared.wait(state);
        }
        if let Some(e) = state.error.take() {
            return Err(e);
        }
        state.waiting.extend_from_slice(data);
        drop(state);
        self.shared.changed.notify_all();
        Ok(data.len())
    }
    /// Wait until all of it is written.
    fn flush(&mut self) -> io::Result<()> {
        if let Some(out) = &mut self.out {
            return out.flush();
        }
        let mut state = self.shared.lock();
        while state.busy || !state.waiting.is_empty() {
            state = self.shared.wait(state);
        }
        state.error.take().map_or(Ok(()), Err)
    }
}

/// Run `f` with an output that writes to `out`, from a thread when it is much.
/// All of it is written on return, also when `f` fails.
pub fn behind<W: Write + Send, T>(
    out: &mut W,
    f: impl FnOnce(&mut Behind<'_, '_, W>) -> io::Result<T>,
) -> io::Result<T> {
    let shared = Shared::default();
    std::thread::scope(|scope| {
        let mut behind = Behind {
            scope,
            shared: &shared,
            out: Some(out),
            written: 0,
            spent: Duration::ZERO,
        };
        let done = f(&mut behind);
        let last = behind.flush();
        if behind.out.is_none() {
            shared.lock().ended = true;
            shared.changed.notify_all();
        }
        done.and_then(|done| last.map(|()| done))
    })
}
