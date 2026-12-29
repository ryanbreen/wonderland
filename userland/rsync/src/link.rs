//! The two streams between the sides: a pipe or the like to another process, or a queue to a thread of
//! this one. What goes out is put in frames, and what comes in is taken out of them.
use crate::{
    receive::{Event, Post},
    say::{tame, Quit, Say},
    trust::Fresh,
};
use bu_rsync::{
    frame::kind,
    wire::{Fault, Result as Read, Source, Writer},
};
use std::{
    fs::File,
    io::{self, Read as _, Write},
    os::{fd::{AsFd, OwnedFd}, unix::fs::FileTypeExt},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

/// How long a side waits before it looks whether it should end.
const STEP: Duration = Duration::from_millis(MILLIS.unsigned_abs() as u64);
const MILLIS: i32 = 250;
/// A frame ends when it has so many bytes, and one more piece can come on top of them.
const FULL: usize = 28_000;
/// So many bytes are read at once. A pipe holds as many.
const BULK: usize = 1 << 16;
/// So many bytes are written at once: less than a pipe holds, so that the two sides need not take turns.
const PART: usize = 1 << 15;
/// Messages that wait for a reader take no more than this.
const MOST_MAIL: usize = 1 << 26;

pub fn lock<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}
/// A signal reaches both ends at once, so that a stream may be gone before this side has seen the signal.
pub fn cause(quit: Quit) -> Quit {
    if signal().is_some() && matches!(quit.code, 10 | 12) {
        return Quit { role: quit.role, ..Quit::new(20, "rsync.c(730)") };
    }
    quit
}
/// The signal that ended the run.
pub fn signal() -> Option<i32> {
    [bu_sys::signal::SIGINT, bu_sys::signal::SIGTERM, bu_sys::signal::SIGHUP]
        .into_iter()
        .find(|n| bu_sys::handlers::caught(*n) > 0)
}
/// An error if a signal has ended the run. What reads or copies a whole file asks for it now and then.
pub fn go_on() -> io::Result<()> {
    if signal().is_some() { Err(io::ErrorKind::Interrupted.into()) } else { Ok(()) }
}
/// How the run ends if a signal has ended it.
pub fn interrupted() -> Option<Quit> {
    signal().map(|_| Quit::new(20, "rsync.c(730)"))
}
/// Copy all that is left of a file.
pub fn copy(from: &File, to: &mut File) -> io::Result<()> {
    while io::copy(&mut io::Read::take(from, 1 << 26), to)? > 0 {
        go_on()?;
    }
    Ok(())
}
/// The one clock of a side for --timeout.
struct Clock {
    start: Instant,
    /// When the last byte came or went, in milliseconds after the start.
    moved: AtomicU64,
    /// It has run out.
    over: AtomicBool,
}
/// What all threads of a side share to end together.
#[derive(Clone)]
pub struct Stop(Arc<AtomicBool>, Option<i64>, Arc<Clock>);
impl Stop {
    /// It ends by itself at the time UNTIL, for --stop-after and --stop-at.
    pub fn at(until: Option<i64>) -> Self {
        Self::with(Arc::default(), until)
    }
    /// The same for a side that does not look at the time, and has a clock of its own.
    pub fn other(&self) -> Self {
        Self::with(self.0.clone(), None)
    }
    fn with(set: Arc<AtomicBool>, until: Option<i64>) -> Self {
        Self(set, until, Arc::new(Clock { start: Instant::now(), moved: AtomicU64::new(0), over: AtomicBool::new(false) }))
    }
    /// A byte came or went.
    fn moved(&self) {
        self.2.moved.store(u64::try_from(self.2.start.elapsed().as_millis()).unwrap_or(u64::MAX), Relaxed);
    }
    /// An error if this side has waited since SINCE, and nothing has moved for so long either way.
    fn in_time(&self, since: Instant, timeout: Duration, role: &str) -> Result<(), Quit> {
        let moved = self.2.start + Duration::from_millis(self.2.moved.load(Relaxed));
        if timeout.is_zero() || since.max(moved).elapsed() <= timeout {
            return Ok(());
        }
        if self.2.over.swap(true, Relaxed) {
            return Err(Self::elsewhere());
        }
        let text = format!("[{role}] io timeout after {} seconds -- exiting", timeout.as_secs());
        Err(Quit::saying(30, "io.c(248)", text))
    }
    /// A signal or the clock has ended the run. Nothing may wait for the other side any more.
    pub fn at_once(&self) -> bool {
        signal().is_some() || self.2.over.load(Relaxed)
    }
    /// Another thread has said why.
    fn elsewhere() -> Quit {
        Quit { code: 12, told: true, ..Quit::default() }
    }
    /// Whether that time has come. It is told once.
    fn late(&self) -> Result<(), Quit> {
        if self.1.is_some_and(|until| crate::time::now() >= until) && !self.0.swap(true, Relaxed) {
            return Err(Quit::saying(30, "io.c(927)", "stopping at requested limit"));
        }
        Ok(())
    }
    pub fn set(&self) {
        self.0.store(true, Relaxed);
    }
    pub fn is_set(&self) -> bool {
        self.0.load(Relaxed) || self.at_once()
    }
    pub fn check(&self) -> Result<(), Quit> {
        if signal().is_some() {
            return Err(Quit::new(20, "rsync.c(730)"));
        }
        self.late()?;
        if crate::ids::is_broken() {
            return Err(Quit::saying(10, "clientserver.c(1010)", "Connection to name-converter failed."));
        }
        if self.0.load(Relaxed) || self.2.over.load(Relaxed) {
            return Err(Self::elsewhere());
        }
        Ok(())
    }
}

/// The place of the error that the other end is gone.
pub const LOST: &str = "io.c(285)";
/// The place of the error that it has thrown the connection away.
pub const RESET: &str = "io.c(340)";

pub enum To {
    Thread(SyncSender<Vec<u8>>, Receiver<Vec<u8>>),
    /// A stream that this process was given. Others may write to it too, so that it stays as it is, and a write can wait.
    File(File),
    /// A pipe of this side's own. No write to it waits.
    Pipe(File),
    /// A connection, which has the same file for both ways. No write to it waits.
    Socket(File),
    /// What is said is forgotten.
    Nobody,
}
impl To {
    /// The way to a program that this side has started, or a connection if it is a SOCKET.
    pub fn own(file: File, socket: bool) -> io::Result<Self> {
        bu_sys::nonblocking(file.as_fd())?;
        Ok(if socket { Self::Socket(file) } else { Self::Pipe(file) })
    }
}
pub enum From {
    Thread(Receiver<Vec<u8>>, Sender<Vec<u8>>),
    File(File),
}
/// A queue from one thread to another. The buffers come back to be filled again.
pub fn queue() -> (To, From) {
    let (to, from) = sync_channel(4);
    let (spare_to, spare) = std::sync::mpsc::channel();
    (To::Thread(to, spare), From::Thread(from, spare_to))
}

/// What waits to be written.
struct Waiting {
    /// Messages go ahead of the data that waits with them.
    messages: Vec<u8>,
    bytes: Vec<u8>,
    /// So much of that data was put before there were frames, and no message can be ahead of it.
    bare: usize,
    /// Where the frame of data that is still open begins.
    frame: Option<usize>,
    framed: bool,
    /// The next data that the other side reads are names without frames.
    names: bool,
    /// All the bytes that were put, without frames and messages.
    put: u64,
    record: Option<Record>,
    /// What is put goes to the record alone.
    only: bool,
}
impl Waiting {
    /// Whether the other side takes a frame behind all that was sent so far. This alone knows it.
    fn takes_frame(&self) -> bool {
        self.framed && self.bare == 0 && !self.names
    }
    fn close(&mut self) {
        if let Some(at) = self.frame.take() {
            let size = self.bytes.len() - at - 4;
            if size == 0 {
                self.bytes.truncate(at);
            } else if let [low, middle, high, 0, ..] = size.to_le_bytes() {
                self.bytes[at..at + 4].copy_from_slice(&[low, middle, high, kind::DATA + 7]);
            } else {
                // A long value is more than one frame can hold.
                let all = self.bytes.split_off(at);
                let mut w = Writer(std::mem::take(&mut self.bytes));
                bu_rsync::frame::write(&mut w, kind::DATA, &all[4..]);
                self.bytes = w.0;
            }
        }
    }
}
/// The batch that a run writes: all that the sender says as data, whichever side that is.
pub struct Record(io::BufWriter<File>, Option<Quit>, Vec<Fresh>);
impl Record {
    /// It and its script take their names at the end, if they are FRESH.
    pub fn new(file: File, fresh: Vec<Fresh>) -> Self {
        Self(io::BufWriter::with_capacity(BULK, file), None, fresh)
    }
    fn note(&mut self, n: usize, result: io::Result<()>) {
        if let (Err(e), None) = (result, &self.1) {
            let (reason, number) = (bu_sys::errno::reason(&e), e.raw_os_error().unwrap_or(0));
            let text = format!("rsync: [Receiver] safe_write failed to write {n} bytes to batch file: {reason} ({number})");
            self.1 = Some(Quit::saying(12, "io.c(387)", text));
        }
    }
    pub fn put(&mut self, bytes: &[u8]) {
        if self.1.is_none() {
            let result = self.0.write_all(bytes);
            self.note(bytes.len(), result);
        }
    }
    fn result(&self) -> Result<(), Quit> {
        self.1.clone().map_or(Ok(()), Err)
    }
    /// All is in the file now.
    pub fn end(mut self) -> Result<(), Quit> {
        let result = self.0.flush();
        self.note(self.0.buffer().len(), result);
        self.result()?;
        for fresh in self.2.drain(..) {
            fresh.settle().map_err(|e| {
                let (reason, number) = (bu_sys::errno::reason(&e), e.raw_os_error().unwrap_or(0));
                Quit::saying(11, "batch.c(271)", format!("rsync: [Receiver] Batch file rename error: {reason} ({number})"))
            })?;
        }
        Ok(())
    }
}
struct Pace {
    /// Bytes in a second.
    limit: f64,
    since: Instant,
    sent: f64,
}
struct Shared {
    waiting: Mutex<Waiting>,
    to: Mutex<Option<To>>,
    pace: Option<Mutex<Pace>>,
    wrote: AtomicU64,
    /// What was written before the statistics began to count.
    before: AtomicU64,
    timeout: Duration,
    /// After how many seconds the other side takes this one for lost.
    patience: Arc<AtomicU64>,
    last: Mutex<Instant>,
    /// Only a part of a frame was written. All that comes behind it would be taken for the rest.
    cut: AtomicBool,
    /// How much came the other way, and who reads it.
    heard: Mutex<(u64, &'static str)>,
    stop: Stop,
}
/// The way out. Any thread can put a message in it, and one of them sends it off.
#[derive(Clone)]
pub struct Out(Arc<Shared>);
impl Out {
    pub fn new(to: To, timeout: u64, limit: Option<u64>, stop: Stop) -> Self {
        let pace = limit.map(|limit| {
            Mutex::new(Pace { limit: limit as f64 * 1024.0, since: Instant::now(), sent: 0.0 })
        });
        Self(Arc::new(Shared {
            waiting: Mutex::new(Waiting { messages: Vec::new(), bytes: Vec::new(), bare: 0, frame: None, framed: false, names: false, put: 0, record: None, only: false }),
            to: Mutex::new(Some(to)),
            pace,
            wrote: AtomicU64::new(0),
            before: AtomicU64::new(0),
            timeout: Duration::from_secs(timeout),
            patience: Arc::new(AtomicU64::new(timeout)),
            last: Mutex::new(Instant::now()),
            cut: AtomicBool::new(false),
            heard: Mutex::new((0, "sender")),
            stop,
        }))
    }
    /// From here on all is in frames, or not.
    pub fn frames(&self, on: bool) {
        let mut waiting = lock(&self.0.waiting);
        waiting.close();
        if on && !waiting.framed {
            waiting.bare = waiting.bytes.len();
        }
        waiting.framed = on;
        // What is without frames are those names.
        waiting.names &= on;
    }
    /// Names without frames follow, whenever that is.
    pub fn names_follow(&self) {
        lock(&self.0.waiting).names = true;
    }
    pub fn framed(&self) -> bool {
        lock(&self.0.waiting).framed
    }
    /// The data alone that was put so far.
    pub fn put_so_far(&self) -> u64 {
        lock(&self.0.waiting).put
    }
    pub fn wrote(&self) -> u64 {
        self.all() - self.0.before.load(Relaxed)
    }
    fn all(&self) -> u64 {
        let waiting = lock(&self.0.waiting);
        self.0.wrote.load(Relaxed) + (waiting.bytes.len() + waiting.messages.len()) as u64
    }
    /// The statistics count from here on.
    pub fn count(&self) {
        self.0.before.store(self.all(), Relaxed);
    }
    /// From here on all data goes to RECORD too.
    pub fn record(&self, record: Option<Record>) {
        lock(&self.0.waiting).record = record;
    }
    pub fn only_record(&self, on: bool) {
        lock(&self.0.waiting).only = on;
    }
    pub fn end_record(&self) -> Result<(), Quit> {
        let record = lock(&self.0.waiting).record.take();
        record.map_or(Ok(()), Record::end)
    }
    /// Put data in line. It has to be sent off with `flush`.
    pub fn put<T>(&self, fill: impl FnOnce(&mut Writer) -> T) -> T {
        let mut waiting = lock(&self.0.waiting);
        let waiting = &mut *waiting;
        if waiting.only {
            let mut w = Writer(Vec::new());
            let result = fill(&mut w);
            waiting.put += w.0.len() as u64;
            waiting.record.iter_mut().for_each(|record| record.put(&w.0));
            return result;
        }
        if waiting.framed && waiting.frame.is_none() {
            waiting.frame = Some(waiting.bytes.len());
            waiting.bytes.extend_from_slice(&[0; 4]);
        }
        let mut w = Writer(std::mem::take(&mut waiting.bytes));
        let before = w.0.len();
        let result = fill(&mut w);
        waiting.bytes = w.0;
        waiting.put += (waiting.bytes.len() - before) as u64;
        waiting.record.iter_mut().for_each(|record| record.put(&waiting.bytes[before..]));
        if waiting.frame.is_some_and(|at| waiting.bytes.len() - at >= FULL) {
            waiting.close();
        }
        result
    }
    /// A message, which can stand between any two pieces of data. Without frames only a text can be told.
    pub fn message(&self, kind: u8, bytes: &[u8]) {
        let mut waiting = lock(&self.0.waiting);
        if !waiting.framed {
            drop(waiting);
            if matches!(kind, kind::ERROR | kind::INFO) {
                let _ = io::stderr().write_all(bytes);
            }
            return;
        }
        let mut w = Writer(std::mem::take(&mut waiting.messages));
        bu_rsync::frame::write(&mut w, kind, bytes);
        waiting.messages = w.0;
    }
    /// Send off what waits if it is much.
    pub fn bulk(&self) -> Result<(), Quit> {
        self.0.stop.check()?;
        let (size, only) = {
            let waiting = lock(&self.0.waiting);
            waiting.record.as_ref().map_or(Ok(()), Record::result)?;
            (waiting.bytes.len(), waiting.only)
        };
        match only {
            false if size >= PART => self.send(),
            _ => Ok(()),
        }
    }
    pub fn flush(&self) -> Result<(), Quit> {
        self.0.stop.check()?;
        self.send()
    }
    /// The same at the end of a run that was stopped, too.
    pub fn send(&self) -> Result<(), Quit> {
        self.send_off(true)
    }
    pub fn at_once(&self) -> bool {
        self.0.stop.at_once()
    }
    /// The last words of a run that a signal or the clock has ended: only messages, and only if they need not wait.
    pub fn say_at_once(&self) {
        {
            let mut waiting = lock(&self.0.waiting);
            waiting.bytes.clear();
            waiting.frame = None;
        }
        let _ = self.send_off(false);
    }
    /// NEWS says that this is more than a sign of life, for which no clock starts anew.
    fn send_off(&self, news: bool) -> Result<(), Quit> {
        let mut to = lock(&self.0.to);
        if self.0.cut.load(Relaxed) {
            return Err(Stop::elsewhere());
        }
        let bytes = {
            let mut waiting = lock(&self.0.waiting);
            waiting.close();
            if matches!(*to, None | Some(To::Nobody)) {
                waiting.bytes.clear();
                waiting.messages.clear();
            }
            if waiting.bytes.is_empty() && waiting.messages.is_empty() {
                return Ok(());
            }
            let bare = std::mem::take(&mut waiting.bare).min(waiting.bytes.len());
            if !waiting.messages.is_empty() {
                let messages = std::mem::take(&mut waiting.messages);
                waiting.bytes.splice(bare..bare, messages);
            }
            let spare = match &*to {
                Some(To::Thread(_, spare)) => spare.try_recv().unwrap_or_default(),
                _ => Vec::new(),
            };
            std::mem::replace(&mut waiting.bytes, spare)
        };
        self.0.wrote.fetch_add(bytes.len() as u64, Relaxed);
        // With --bwlimit the other side hears something four times in a second.
        let most = self.0.pace.as_ref().map_or(usize::MAX, |pace| (lock(pace).limit / 4.0).max(512.0) as usize);
        let lost = |error: &io::Error| {
            if matches!(error.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset) {
                return self.gone();
            }
            let reason = bu_sys::errno::reason(error);
            let number = error.raw_os_error().unwrap_or(0);
            Quit::saying(10, "io.c(848)", format!("rsync: [sender] write error: {reason} ({number})"))
        };
        match to.as_mut() {
            None | Some(To::Nobody) => {}
            Some(To::Thread(to, _)) if self.0.stop.at_once() => drop(to.try_send(bytes)),
            Some(To::Thread(to, _)) if bytes.len() <= most => {
                self.slow_down(bytes.len());
                to.send(bytes).map_err(|_| self.gone())?;
            }
            Some(To::Thread(to, _)) => {
                for part in bytes.chunks(most) {
                    self.slow_down(part.len());
                    to.send(part.to_vec()).map_err(|_| self.gone())?;
                }
            }
            Some(it @ (To::File(_) | To::Pipe(_) | To::Socket(_))) => {
                let waits = matches!(it, To::File(_));
                let (To::File(file) | To::Pipe(file) | To::Socket(file)) = it else { return Ok(()) };
                let result = bytes.chunks(most).enumerate().try_for_each(|(n, part)| {
                    self.slow_down(part.len());
                    self.write(file, waits, part, news).inspect_err(|_| {
                        self.0.cut.fetch_or(n > 0, Relaxed);
                    })
                });
                let mut waiting = lock(&self.0.waiting);
                if waiting.bytes.capacity() == 0 {
                    waiting.bytes = bytes;
                    waiting.bytes.clear();
                }
                result.map_err(|e| e.unwrap_or_else(|e| lost(&e)))?;
            }
        }
        *lock(&self.0.last) = Instant::now();
        if news {
            self.0.stop.moved();
        }
        Ok(())
    }
    /// Write all BYTES. WAITS says that a write to FILE can wait. A run that has to end at once waits for nothing.
    fn write(&self, file: &mut File, waits: bool, bytes: &[u8], news: bool) -> Result<(), Result<Quit, io::Error>> {
        let (stop, timeout) = (&self.0.stop, self.0.timeout);
        let mut since = Instant::now();
        let mut at = 0;
        let result = loop {
            if at == bytes.len() {
                return Ok(());
            }
            let now = stop.at_once();
            // So much fits in a pipe that is ready. Without a limit of time a write may wait.
            let careful = waits && (now || !timeout.is_zero());
            let asked = Instant::now();
            let ready = !careful || match bu_sys::terminal::poll_output(file.as_fd(), if now { 0 } else { MILLIS }) {
                // An answer ahead of time is an error, which the write tells.
                Ok(ready) => ready || !now && asked.elapsed() < STEP / 2,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => false,
                Err(e) => break Err(e),
            };
            if ready {
                let part = if careful { &bytes[at..bytes.len().min(at + 512)] } else { &bytes[at..] };
                match file.write(part) {
                    Ok(n) => {
                        at += n;
                        since = Instant::now();
                        if news {
                            stop.moved();
                        }
                        continue;
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        if !now {
                            let _ = bu_sys::terminal::poll_output(file.as_fd(), MILLIS);
                        }
                    }
                    Err(e) => break Err(e),
                }
            }
            let state = if now { Err(Stop::elsewhere()) } else { stop.check().and_then(|()| stop.in_time(since, timeout, "sender")) };
            if let Err(quit) = state {
                self.0.cut.store(at > 0, Relaxed);
                return Err(Ok(quit));
            }
        };
        result.map_err(Err)
    }
    /// Nobody is at the other end any more.
    fn gone(&self) -> Quit {
        let (heard, role) = *lock(&self.0.heard);
        gone(heard, role)
    }
    /// Keep to --bwlimit.
    fn slow_down(&self, n: usize) {
        let Some(pace) = &self.0.pace else { return };
        let mut pace = lock(pace);
        let passed = pace.since.elapsed().as_secs_f64();
        pace.sent = (pace.sent - passed * pace.limit).max(0.0) + n as f64;
        pace.since = Instant::now();
        let ahead = pace.sent / pace.limit;
        if ahead > 0.1 {
            let until = Instant::now() + Duration::from_secs_f64(ahead);
            while !self.0.stop.is_set() && until > Instant::now() {
                std::thread::sleep(until.saturating_duration_since(Instant::now()).min(STEP));
            }
        }
    }
    /// From here on the other side hears that this one is still there, whatever this one does: it may read a big file for
    /// longer than the other one waits. A DAEMON may have a limit of which this side has not heard yet, or never does.
    pub fn live(&self, daemon: bool) {
        if daemon {
            self.0.patience.store(1, Relaxed);
        }
        if self.0.patience.load(Relaxed) == 0 || !self.framed() {
            return;
        }
        let out = Arc::downgrade(&self.0);
        // Without the thread only a long wait can fail.
        let _ = std::thread::Builder::new().spawn(move || loop {
            std::thread::sleep(STEP / 2);
            match out.upgrade() {
                Some(out) if !out.stop.is_set() => Self(out).alive(),
                _ => return,
            }
        });
    }
    /// Tell the other side that this one is still there, if it was silent for long. Where that would have to wait, the other
    /// side has enough to read, or this one is writing.
    fn alive(&self) {
        let half = Duration::from_secs(self.0.patience.load(Relaxed)) / 2;
        let Ok(mut to) = self.0.to.try_lock() else { return };
        if half.is_zero() || lock(&self.0.last).elapsed() < half || self.0.cut.load(Relaxed) || !lock(&self.0.waiting).takes_frame() {
            return;
        }
        let empty = (u32::from(kind::DATA + 7) << 24).to_le_bytes();
        let sent = match to.as_mut() {
            Some(To::Thread(to, _)) => to.try_send(empty.to_vec()).map_or(0, |()| empty.len()),
            Some(To::File(file) | To::Pipe(file) | To::Socket(file)) => match bu_sys::terminal::poll_output(file.as_fd(), 0) {
                Ok(true) => file.write(&empty).unwrap_or(0),
                _ => 0,
            },
            _ => 0,
        };
        self.0.cut.fetch_or(sent > 0 && sent < empty.len(), Relaxed);
        self.0.wrote.fetch_add(sent as u64, Relaxed);
        if sent > 0 {
            *lock(&self.0.last) = Instant::now();
        }
    }
    /// End the stream, so that the other side sees it.
    pub fn end(&self) {
        if let Some(To::Socket(file)) = lock(&self.0.to).take() {
            let _ = std::net::TcpStream::from(OwnedFd::from(file)).shutdown(std::net::Shutdown::Write);
        }
    }
}
fn gone(received: u64, role: &str) -> Quit {
    let text = format!("rsync: connection unexpectedly closed ({received} bytes received so far) [{role}]");
    Quit::saying(12, LOST, text)
}

/// The way in.
pub struct In {
    from: From,
    bytes: Vec<u8>,
    at: usize,
    /// So many bytes the next read may bring, and any read.
    room: usize,
    most: usize,
    /// The bytes of the frame that are still to come.
    left: usize,
    framed: bool,
    joined: Vec<u8>,
    taken: usize,
    received: u64,
    before: u64,
    timeout: Duration,
    stop: Stop,
    role: &'static str,
    /// What is sent off before this side waits.
    out: Option<Out>,
    say: Arc<Say>,
    failed: Option<Quit>,
    /// The messages that are not only a text, and what was said behind them.
    pub mail: Vec<(u8, Vec<u8>)>,
    /// The size of all of them.
    mailed: usize,
    /// Who hears at once that a file could not be sent. No data may come behind that message.
    pub lost: Option<Post>,
    /// Where all data goes too.
    pub record: Option<Record>,
    /// How long the other side waits, and whether its first frame tells that.
    patience: Arc<AtomicU64>,
    pub tells: bool,
    /// The other side is a daemon, whose status nobody sees: a text of the first kind says that something was not copied.
    pub daemon: bool,
}
impl In {
    pub fn new(from: From, timeout: u64, stop: Stop, say: Arc<Say>, role: &'static str) -> Self {
        // A socket has more than a pipe when much comes.
        let pipe = !matches!(&from, From::File(file) if file.metadata().is_ok_and(|it| !it.file_type().is_fifo()));
        Self {
            from,
            bytes: Vec::new(),
            at: 0,
            room: BULK,
            most: if pipe { BULK } else { 4 * BULK },
            left: 0,
            framed: false,
            joined: Vec::new(),
            taken: 0,
            received: 0,
            before: 0,
            timeout: Duration::from_secs(timeout),
            stop,
            role,
            out: None,
            say,
            failed: None,
            mail: Vec::new(),
            mailed: 0,
            lost: None,
            record: None,
            patience: Arc::default(),
            tells: false,
            daemon: false,
        }
    }
    pub fn frames(&mut self, on: bool) {
        self.framed = on;
        self.left = 0;
    }
    pub fn framed(&self) -> bool {
        self.framed
    }
    /// The bytes that were used since `count`.
    /// The data alone that was read so far, without frames and messages.
    pub fn data(&self) -> u64 {
        self.taken as u64
    }
    pub fn read(&self) -> u64 {
        self.received - (self.bytes.len() - self.at) as u64 - self.before
    }
    /// The bytes that came, those that wait to be used among them.
    pub fn came(&self) -> u64 {
        self.received - self.before
    }
    /// What came so far was only the way to the conversation.
    pub fn restart(&mut self) {
        self.received = (self.bytes.len() - self.at) as u64;
    }
    /// The statistics count from here on.
    pub fn mark(&mut self) {
        self.before = 0;
        self.before = self.read();
    }
    pub fn flushes(&mut self, out: Option<Out>) {
        if let Some(out) = &out {
            *lock(&out.0.heard) = (self.received, self.role);
            self.patience = out.0.patience.clone();
        }
        self.out = out;
    }
    /// What was agreed on ahead of the conversation says how it goes on.
    pub fn renew(&mut self, timeout: u64, stop: Stop, say: Arc<Say>, role: &'static str) {
        (self.timeout, self.stop, self.say, self.role) = (Duration::from_secs(timeout), stop, say, role);
    }
    pub fn acts_as(&mut self, role: &'static str) {
        self.role = role;
    }
    /// Why a read failed.
    pub fn quit(&mut self, fault: Fault) -> Quit {
        self.failed.take().unwrap_or_else(|| {
            Quit::saying(12, "io.c(1500)", format!("rsync: unexpected data [{}]: {fault}", self.role))
        })
    }
    /// Read, and turn a fault into the end of the run.
    pub fn get<T>(&mut self, read: impl FnOnce(&mut Self) -> Read<T>) -> Result<T, Quit> {
        read(self).map_err(|fault| self.quit(fault))
    }
    fn fail<T>(&mut self, quit: Quit) -> Read<T> {
        self.failed.get_or_insert(quit);
        Err(Fault { at: self.taken, what: String::new() })
    }
    fn arrived(&mut self, bytes: Vec<u8>) {
        self.stop.moved();
        self.received += bytes.len() as u64;
        if self.at == self.bytes.len() {
            let old = std::mem::replace(&mut self.bytes, bytes);
            self.at = 0;
            if let From::Thread(_, spare) = &self.from {
                let mut old = old;
                old.clear();
                let _ = spare.send(old);
            }
        } else {
            self.bytes.drain(..self.at);
            self.at = 0;
            self.bytes.extend_from_slice(&bytes);
        }
    }
    /// Wait for more bytes. Gives false at the end of the stream.
    fn more(&mut self) -> Result<bool, Quit> {
        if let Some(out) = &self.out {
            lock(&out.0.heard).0 = self.received;
            out.flush()?;
        }
        if let Some(lost) = &self.lost {
            let _ = lost.send();
        }
        if !self.role.is_empty() {
            self.say.flush();
        }
        let since = Instant::now();
        loop {
            self.stop.check()?;
            match &mut self.from {
                From::Thread(from, _) => match from.recv_timeout(STEP) {
                    Ok(bytes) => {
                        self.arrived(bytes);
                        return Ok(true);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Ok(false),
                },
                From::File(file) => {
                    let ready = bu_sys::terminal::poll_inputs(&[file.as_fd()], MILLIS);
                    if matches!(&ready, Err(e) if e.kind() == io::ErrorKind::Interrupted) {
                        // Nothing may be there to read, and a signal ends the wait only once.
                        continue;
                    }
                    if ready.map_or(true, |ready| ready[0]) {
                        // The buffer keeps its length, so that it need not be filled with zeros for each read.
                        let old = self.bytes.len() - self.at;
                        self.bytes.copy_within(self.at.., 0);
                        self.at = 0;
                        if self.bytes.len() < old + self.room {
                            self.bytes.resize(old + self.room, 0);
                        }
                        let n = match file.read(&mut self.bytes[old..old + self.room]) {
                            Ok(n) => n,
                            Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) => {
                                self.bytes.truncate(old);
                                continue;
                            }
                            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {
                                self.bytes.truncate(old);
                                let number = e.raw_os_error().unwrap_or(0);
                                let text = format!("rsync: [{}] read error: {} ({number})", self.role, bu_sys::errno::reason(&e));
                                return Err(Quit::saying(12, RESET, text));
                            }
                            Err(_) => 0,
                        };
                        self.bytes.truncate(old + n);
                        self.room = if n == self.room { self.most } else { n.clamp(BULK, self.most) };
                        self.received += n as u64;
                        self.stop.moved();
                        return Ok(n > 0);
                    }
                }
            }
            self.stop.in_time(since, self.timeout, self.role)?;
        }
    }
    /// N bytes as they came, frames and all.
    fn raw(&mut self, n: usize) -> Read<&[u8]> {
        while self.bytes.len() - self.at < n {
            match self.more() {
                Ok(true) => {}
                Ok(false) => {
                    let quit = gone(self.received, self.role);
                    return self.fail(quit);
                }
                Err(quit) => return self.fail(quit),
            }
        }
        self.at += n;
        Ok(&self.bytes[self.at - n..self.at])
    }
    /// Read frames until one has data.
    fn frame(&mut self) -> Read<()> {
        while self.left == 0 {
            if !self.framed {
                self.left = usize::MAX;
                break;
            }
            let mut head = [0; 4];
            head.copy_from_slice(self.raw(4)?);
            let size = usize::from(head[0]) | usize::from(head[1]) << 8 | usize::from(head[2]) << 16;
            let Some(kind) = head[3].checked_sub(7) else {
                let text = format!("unexpected tag {} [{}]", i32::from(head[3]) - 7, self.role);
                return self.fail(Quit::saying(12, "io.c(1896)", text));
            };
            if std::mem::take(&mut self.tells) {
                self.patience.store(self.timeout.as_secs(), Relaxed);
            }
            if kind == kind::DATA {
                self.left = size;
                continue;
            }
            const KNOWN: [u8; 10] = [
                kind::ERROR, kind::INFO, kind::REFUSED, kind::WARNING, kind::IO_ERROR, kind::TIMEOUT, kind::EXIT, kind::SUCCESS, kind::DELETED,
                kind::NOT_SENT,
            ];
            let bytes = if KNOWN.contains(&kind) { self.raw(size)?.to_vec() } else { Vec::new() };
            if kind == kind::ERROR && self.daemon {
                self.say.failed.store(1, Relaxed);
            }
            match kind {
                kind::INFO if self.mail.is_empty() => self.say.info(&tame(&bytes)),
                kind::ERROR | kind::REFUSED | kind::WARNING if self.mail.is_empty() => self.say.error(&tame(&bytes)),
                kind::EXIT => {
                    let code = <[u8; 4]>::try_from(&*bytes).map_or(12, i32::from_le_bytes);
                    if code != 0 {
                        // What is no status of a program is an error all the same.
                        let code = u8::try_from(code).unwrap_or(12);
                        return self.fail(Quit { code, told: true, ..Quit::default() });
                    }
                }
                kind::TIMEOUT => {
                    // A daemon ends the connection when it hears nothing for so long.
                    let seconds = <[u8; 4]>::try_from(&*bytes).map_or(0, u32::from_le_bytes).into();
                    if seconds > 0 {
                        let _ = self.patience.fetch_update(Relaxed, Relaxed, |own| Some(if own == 0 { seconds } else { own.min(seconds) }));
                    }
                }
                kind::IO_ERROR => {
                    let error = <[u8; 4]>::try_from(&*bytes).map_or(0, u32::from_le_bytes);
                    self.say.io_error.fetch_or(error, Relaxed);
                }
                kind::NOT_SENT => {
                    if let (Some(tell), Ok(index)) = (&self.lost, <[u8; 4]>::try_from(&*bytes)) {
                        let _ = tell.tell(Event::Lost(i32::from_le_bytes(index)));
                    }
                }
                kind::ERROR | kind::INFO | kind::REFUSED | kind::WARNING | kind::SUCCESS | kind::DELETED => {
                    self.mailed = if self.mail.is_empty() { 0 } else { self.mailed } + bytes.len() + 64;
                    if self.mailed > MOST_MAIL {
                        let text = format!("more messages than can wait [{}]", self.role);
                        return self.fail(Quit::saying(12, "io.c(1896)", text));
                    }
                    self.mail.push((kind, bytes));
                }
                _ => {
                    let text = format!("unexpected tag {kind} [{}]", self.role);
                    return self.fail(Quit::saying(12, "io.c(1896)", text));
                }
            }
        }
        Ok(())
    }
    /// Up to N bytes of data, as many as are there at once.
    pub fn piece(&mut self, n: usize) -> Read<&[u8]> {
        self.frame()?;
        if self.at == self.bytes.len() {
            self.raw(1)?;
            self.at -= 1;
        }
        let n = n.min(self.left).min(self.bytes.len() - self.at);
        self.left -= n;
        self.taken += n;
        self.at += n;
        self.recorded(n)
    }
    /// The last N bytes were data.
    fn recorded(&mut self, n: usize) -> Read<&[u8]> {
        if let Some(record) = &mut self.record {
            record.put(&self.bytes[self.at - n..self.at]);
            if let Err(quit) = record.result() {
                return self.fail(quit);
            }
        }
        Ok(&self.bytes[self.at - n..self.at])
    }
    /// Read all that still comes, and forget it, until DONE says that nobody waits any more for this side to do
    /// that, or until the stream ends.
    pub fn swallow(&mut self, done: impl Fn() -> bool) {
        const SHORT: Duration = Duration::from_millis(20);
        let mut waste = Vec::new();
        while !done() {
            match &mut self.from {
                From::Thread(from, _) => {
                    if let Err(RecvTimeoutError::Disconnected) = from.recv_timeout(SHORT) {
                        break;
                    }
                }
                From::File(file) => {
                    match bu_sys::terminal::poll_inputs(&[file.as_fd()], 20) {
                        Ok(ready) if !ready[0] => continue,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        _ => {}
                    }
                    waste.resize(BULK, 0);
                    match file.read(&mut waste) {
                        Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) => {}
                        Ok(0) | Err(_) => break,
                        Ok(_) => self.stop.moved(),
                    }
                }
            }
            // What was read before has lost what belongs to it.
            self.bytes.clear();
            (self.at, self.left) = (0, 0);
        }
    }
    /// Read messages that came behind the data, up to the end of the stream. Gives the error that the other
    /// side ended with, if it has said so, or that a signal or the clock has ended this one.
    pub fn drain(&mut self) -> Option<Quit> {
        // Some of a frame of data can be left, of which nothing is needed any more.
        while self.framed && self.piece(usize::MAX).is_ok() {}
        self.failed.take().filter(|quit| quit.told || self.stop.at_once())
    }
}
impl Source for In {
    fn at(&self) -> usize {
        self.taken
    }
    fn take(&mut self, n: usize) -> Read<&[u8]> {
        if n == 0 {
            return Ok(&[]);
        }
        self.frame()?;
        if self.left >= n {
            self.left -= n;
            self.taken += n;
            self.raw(n)?;
            return self.recorded(n);
        }
        let mut joined = std::mem::take(&mut self.joined);
        joined.clear();
        while joined.len() < n {
            let part = self.piece(n - joined.len())?;
            joined.extend_from_slice(part);
        }
        self.joined = joined;
        Ok(&self.joined)
    }
}
