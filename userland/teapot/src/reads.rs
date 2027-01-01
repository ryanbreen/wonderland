//! Threads for work with files that can take long, so that it does not hold up the other clients of a
//! worker: reading them from a slow disk, and all that clients do to them by WebDAV.
use crate::{conf::Pool, reply::read, room::Hall};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::{self, Read, Write},
    os::unix::{fs::FileExt, net::UnixStream},
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
};

/// Something for a thread to do.
pub type Task = Box<dyn FnOnce() + Send>;
#[derive(Default)]
struct Queue {
    tasks: VecDeque<Task>,
    /// How many threads there are, and how many of them have nothing to do.
    count: usize,
    idle: usize,
}
/// What the threads of a crew share: the tasks, what wakes a thread for one, and what tells that there
/// is none left.
#[derive(Default)]
struct Common {
    queue: Mutex<Queue>,
    more: Condvar,
    rest: Condvar,
}
/// Threads that do one task after another. Each one begins when there is first something for it.
#[derive(Clone)]
pub struct Crew {
    threads: usize,
    /// How many tasks may wait for a thread.
    most: usize,
    /// How much room each has for calls within calls.
    stack: usize,
    common: Arc<Common>,
}
/// A task that no thread takes.
pub struct Refused {
    pub task: Task,
    /// Whether as many as may wait do so. Otherwise no thread can begin.
    pub is_full: bool,
}
impl Crew {
    /// The same threads, for a caller that lets only so many tasks wait.
    pub fn with_most(&self, most: usize) -> Self {
        Self {
            most,
            ..self.clone()
        }
    }
    pub fn new(threads: usize, most: usize, stack: usize) -> Self {
        Self {
            threads,
            most,
            stack,
            common: Arc::default(),
        }
    }
    /// Give it a task, which can come back.
    pub fn give(&self, task: Task) -> Result<(), Refused> {
        let mut queue = lock(&self.common.queue);
        let is_busy = queue.tasks.len() >= queue.idle;
        if is_busy && queue.count < self.threads {
            let common = Arc::clone(&self.common);
            let thread = std::thread::Builder::new().stack_size(self.stack);
            let begun = thread.spawn(move || common.serve());
            queue.count += usize::from(begun.is_ok());
        } else if is_busy && queue.tasks.len() - queue.idle >= self.most {
            let is_full = true;
            return Err(Refused { task, is_full });
        }
        if queue.count == 0 {
            let is_full = false;
            return Err(Refused { task, is_full });
        }
        queue.tasks.push_back(task);
        self.common.more.notify_one();
        Ok(())
    }
    /// Wait until all tasks are done.
    pub fn settle(&self) {
        let mut queue = lock(&self.common.queue);
        while !queue.tasks.is_empty() || queue.idle < queue.count {
            let woken = self.common.rest.wait(queue);
            queue = woken.unwrap_or_else(PoisonError::into_inner);
        }
    }
}
impl Common {
    /// What a thread does.
    fn serve(&self) {
        loop {
            let mut queue = lock(&self.queue);
            let task = loop {
                if let Some(task) = queue.tasks.pop_front() {
                    break task;
                }
                queue.idle += 1;
                self.rest.notify_all();
                let woken = self.more.wait(queue);
                queue = woken.unwrap_or_else(PoisonError::into_inner);
                queue.idle -= 1;
            };
            drop(queue);
            task();
        }
    }
}
/// What comes of a task, for the one that waits for it.
pub struct Job<T>(Arc<(Mutex<Option<T>>, AtomicU64)>);
impl<T> Job<T> {
    /// What came of it, or nothing as long as it is not done. Then the end of it is news for OWNER.
    pub fn take(&self, owner: u64) -> Option<T> {
        self.0 .1.store(owner, SeqCst);
        lock(&self.0 .0).take()
    }
}
/// The threads of a pool, which the configuration names.
struct Own {
    pool: Pool,
    crew: Crew,
}
/// The connections whose tasks are done, and what wakes the worker for them.
struct Done {
    tokens: Mutex<Vec<u64>>,
    bell: UnixStream,
}
impl Done {
    fn add(&self, token: u64) {
        let mut tokens = lock(&self.tokens);
        // One sound of the bell is enough for all that come before the worker looks.
        if tokens.is_empty() {
            let _ = (&self.bell).write(&[0]);
        }
        tokens.push(token);
    }
}
/// The threads of a worker.
pub struct Crews {
    crews: RefCell<Vec<Own>>,
    done: Arc<Done>,
    pub bell: UnixStream,
    /// The memory for pictures.
    pub halls: [RefCell<Hall>; 2],
}

/// Nothing here breaks where a thread does.
fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Crews {
    pub fn new() -> io::Result<Self> {
        let (bell, far) = UnixStream::pair()?;
        bell.set_nonblocking(true)?;
        far.set_nonblocking(true)?;
        let tokens = Mutex::default();
        Ok(Self {
            crews: RefCell::default(),
            done: Arc::new(Done { tokens, bell: far }),
            bell,
            halls: Default::default(),
        })
    }
    /// Have a connection go on in the next turn.
    pub fn ring(&self, token: u64) {
        self.done.add(token);
    }
    /// The connections that can go on, each once.
    pub fn done(&self) -> Vec<u64> {
        let _ = (&self.bell).read(&mut [0; 64]);
        let mut tokens = std::mem::take(&mut *lock(&self.done.tokens));
        tokens.sort_unstable();
        tokens.dedup();
        tokens
    }
    /// The threads of a pool.
    fn of(&self, pool: &Pool) -> Crew {
        let mut crews = self.crews.borrow_mut();
        if let Some(own) = crews.iter().find(|own| own.pool == *pool) {
            return own.crew.clone();
        }
        let crew = Crew::new(pool.threads, pool.most, 1 << 17);
        let (pool, own) = (pool.clone(), crew.clone());
        crews.push(Own { pool, crew: own });
        crew
    }
    /// Have a crew do something whose end is news for a connection. Where it cannot, the worker does
    /// it here.
    pub fn start<T: Send + 'static>(
        &self,
        crew: &Crew,
        token: u64,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Job<T> {
        let (job, task) = self.task(token, || (), work);
        if let Err(refused) = crew.give(task) {
            (refused.task)();
        }
        job
    }
    /// A task for a crew, and what comes of it. Once `wait` is over and nobody is there any more that
    /// it is for, it is not done at all.
    pub fn task<T: Send + 'static>(
        &self,
        token: u64,
        wait: impl FnOnce() + Send + 'static,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> (Job<T>, Task) {
        let shared = Arc::new((Mutex::new(None), AtomicU64::new(token)));
        let (own, done) = (Arc::clone(&shared), Arc::clone(&self.done));
        let task = Box::new(move || {
            wait();
            if Arc::strong_count(&own) > 1 {
                let result = work();
                *lock(&own.0) = Some(result);
                done.add(own.1.load(SeqCst));
            }
        });
        (Job(shared), task)
    }
    /// What makes the worker look at a connection again, from any thread.
    pub fn waker(&self, token: u64) -> impl FnOnce() + Send + 'static {
        let done = Arc::clone(&self.done);
        move || done.add(token)
    }
}
/// What a thread is to read.
struct Reading {
    file: Arc<File>,
    at: u64,
    size: usize,
    align: usize,
    /// Whether the bytes only have to be in the memory of the system, for sendfile(2).
    is_warming: bool,
}
impl Reading {
    fn go(&self) -> io::Result<Vec<u8>> {
        if self.is_warming {
            return warm(self).map(|()| Vec::new());
        }
        let mut out = Vec::with_capacity(self.size);
        read(&self.file, self.at, self.size, self.align, &mut out).map(|()| out)
    }
}
fn warm(task: &Reading) -> io::Result<()> {
    let mut room = [0; 1 << 15];
    let (mut at, end) = (task.at, task.at + task.size as u64);
    while at < end {
        match task.file.read_at(&mut room, at) {
            // Whoever sends it finds that it got shorter.
            Ok(0) => break,
            Ok(count) => at += count as u64,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// What a thread reads for one body, or has read.
pub struct Ahead {
    at: u64,
    size: usize,
    is_warming: bool,
    result: Arc<Mutex<Option<io::Result<Vec<u8>>>>>,
    /// What came of it, once it is here.
    bytes: Option<Vec<u8>>,
}
/// How far a body has gone.
#[derive(PartialEq)]
pub enum State {
    /// So many bytes from there on are here.
    Here(usize),
    Waits,
    /// Nobody has them.
    Nowhere,
}
impl Ahead {
    /// What there is of the bytes that begin at a place. The error is the one of the thread.
    pub fn state(&mut self, at: u64, is_warming: bool) -> io::Result<State> {
        if self.bytes.is_none() {
            let Some(result) = lock(&self.result).take() else {
                return Ok(State::Waits);
            };
            self.bytes = Some(result?);
        }
        let end = self.at + self.size as u64;
        let is_here = self.is_warming == is_warming && (self.at..end).contains(&at);
        Ok(match is_here {
            true => State::Here((end - at) as usize),
            false => State::Nowhere,
        })
    }
    /// Append bytes that are here.
    pub fn take(&mut self, at: u64, count: usize, out: &mut Vec<u8>) {
        let from = (at - self.at) as usize;
        match &mut self.bytes {
            Some(bytes) if out.is_empty() && count == bytes.len() => {
                std::mem::swap(out, bytes);
                // Another range can begin at the same place, and has to read it again.
                self.size = 0;
            }
            Some(bytes) => out.extend(&bytes[from..from + count]),
            None => (),
        }
    }
}
/// The threads for the files of one connection.
#[derive(Clone)]
pub struct Reader {
    pub crews: Rc<Crews>,
    pub pool: Rc<Pool>,
    pub token: u64,
}
impl Reader {
    /// Have a thread do something else for the connection.
    pub fn start<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Job<T> {
        self.crews
            .start(&self.crews.of(&self.pool), self.token, work)
    }
    /// Have bytes read, or only brought into the memory of the system. Nothing means that no
    /// thread takes that on.
    pub fn begin(
        &self,
        file: &Arc<File>,
        (at, size): (u64, usize),
        align: usize,
        is_warming: bool,
    ) -> Option<Ahead> {
        let result = Arc::default();
        let reading = Reading {
            file: Arc::clone(file),
            at,
            size,
            align,
            is_warming,
        };
        let (own, done, token) = (
            Arc::clone(&result),
            Arc::clone(&self.crews.done),
            self.token,
        );
        let task = Box::new(move || {
            let result = reading.go();
            *lock(&own) = Some(result);
            done.add(token);
        });
        let bytes = None;
        self.crews
            .of(&self.pool)
            .give(task)
            .is_ok()
            .then_some(Ahead {
                at,
                size,
                is_warming,
                result,
                bytes,
            })
    }
}

/// Tasks end in some order, and a crew is at rest once all are done. What finds no thread is done at once.
#[test]
fn tasks_have_an_end() {
    let crews = Crews::new().unwrap();
    let crew = Crew::new(2, 100, 1 << 17);
    let gate = Arc::new(Mutex::new(()));
    let shut = lock(&gate);
    let jobs: Vec<_> = (0..10)
        .map(|number| {
            let gate = Arc::clone(&gate);
            crews.start(&crew, number, move || {
                drop(lock(&gate));
                number
            })
        })
        .collect();
    assert!(jobs.iter().all(|job| job.take(7).is_none()) && crews.done().is_empty());
    let none = Crew::new(0, 0, 1 << 17);
    assert_eq!(crews.start(&none, 9, || 5).take(9), Some(5));
    assert_eq!(crews.done(), [9]);
    drop(shut);
    crew.settle();
    let results: Vec<_> = jobs.iter().filter_map(|job| job.take(7)).collect();
    assert_eq!(results, (0..10).collect::<Vec<_>>());
    // The worker hears of the connection that looked last.
    assert_eq!(crews.done(), [7]);
}
