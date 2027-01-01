//! Threads that read files, so that a slow disk does not hold up the other clients of a worker.
use crate::{conf::Pool, reply::read, room::Hall};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::{self, Read, Write},
    os::unix::{fs::FileExt, net::UnixStream},
    rc::Rc,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

/// What a thread is to read, and what came of it.
struct Task {
    file: Arc<File>,
    at: u64,
    size: usize,
    align: usize,
    /// Whether the bytes only have to be in the memory of the system, for sendfile(2).
    is_warming: bool,
    /// The connection that waits for it.
    token: u64,
    result: Arc<Mutex<Option<io::Result<Vec<u8>>>>>,
}
#[derive(Default)]
struct Queue {
    tasks: VecDeque<Task>,
    /// How many threads there are, and how many of them have nothing to do.
    count: usize,
    idle: usize,
}
struct Crew {
    pool: Pool,
    shared: Arc<(Mutex<Queue>, Condvar)>,
}
/// The connections whose reads are done, and what wakes the worker for them.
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
/// The threads of a worker. Each one begins when there is first something for it.
pub struct Crews {
    crews: RefCell<Vec<Crew>>,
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
    /// Give a task to a pool. False means that as many as may wait there do so.
    fn give(&self, pool: &Pool, task: Task) -> bool {
        let mut crews = self.crews.borrow_mut();
        let place = crews.iter().position(|own| own.pool == *pool);
        let place = place.unwrap_or_else(|| {
            let (pool, shared) = (pool.clone(), Arc::default());
            crews.push(Crew { pool, shared });
            crews.len() - 1
        });
        let shared = &crews[place].shared;
        let mut queue = lock(&shared.0);
        let is_busy = queue.tasks.len() >= queue.idle;
        if is_busy && queue.count < pool.threads {
            let (shared, done) = (Arc::clone(shared), Arc::clone(&self.done));
            let thread = std::thread::Builder::new().stack_size(1 << 17);
            let begun = thread.spawn(move || serve(&shared, &done));
            queue.count += usize::from(begun.is_ok());
        } else if is_busy && queue.tasks.len() - queue.idle >= pool.most {
            return false;
        }
        if queue.count == 0 {
            return false;
        }
        queue.tasks.push_back(task);
        shared.1.notify_one();
        true
    }
}
/// What a thread does.
fn serve(shared: &(Mutex<Queue>, Condvar), done: &Done) {
    loop {
        let mut queue = lock(&shared.0);
        let task = loop {
            if let Some(task) = queue.tasks.pop_front() {
                break task;
            }
            queue.idle += 1;
            let woken = shared.1.wait(queue);
            queue = woken.unwrap_or_else(PoisonError::into_inner);
            queue.idle -= 1;
        };
        drop(queue);
        let result = match task.is_warming {
            true => warm(&task).map(|()| Vec::new()),
            false => {
                let mut out = Vec::with_capacity(task.size);
                read(&task.file, task.at, task.size, task.align, &mut out).map(|()| out)
            }
        };
        *lock(&task.result) = Some(result);
        done.add(task.token);
    }
}
fn warm(task: &Task) -> io::Result<()> {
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
        let task = Task {
            file: Arc::clone(file),
            at,
            size,
            align,
            is_warming,
            token: self.token,
            result: Arc::clone(&result),
        };
        let bytes = None;
        self.crews.give(&self.pool, task).then_some(Ahead {
            at,
            size,
            is_warming,
            result,
            bytes,
        })
    }
}
