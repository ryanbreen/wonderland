//! Threads that read the files of the traced programs for strace, which waits for them only so long. A program can be the
//! server of the file system that its own files are on, and it does not answer while strace has stopped it.
use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::rc::Rc;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// How often strace looks for a signal that ends it while it waits.
const WAIT: Duration = Duration::from_millis(50);
/// How long it waits for all that the functions of one call need.
const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 10 });

/// The device of a file system: its major and its minor number.
pub type Device = (u64, u64);
type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    /// The thread of each file system, so that no more than one hangs for it.
    threads: HashMap<Device, Sender<Job>>,
    /// The file systems that did not answer in time.
    silent: HashSet<Device>,
    /// How long strace waited for each of them since a call.
    waited: HashMap<Device, Duration>,
}
impl State {
    fn is_over(&self) -> bool {
        self.waited.values().sum::<Duration>() >= LIMIT
    }
    /// Give up on a file system. Its thread ends when it gets an answer after all.
    fn leave(&mut self, device: Device) {
        self.threads.remove(&device);
        self.silent.insert(device);
        let (major, minor) = device;
        bu_sys::eprintln!("strace: the file system {major}:{minor} does not answer in time, so its functions have no names");
    }
}
#[derive(Clone, Default)]
pub struct Helper(Rc<RefCell<State>>);
impl Helper {
    /// Begin with the functions of another call.
    pub fn begin(&self) {
        self.0.borrow_mut().waited.clear();
    }
    /// Whether the time for this call is over, so that something may be missing that is there.
    pub fn is_over(&self) -> bool {
        self.0.borrow().is_over()
    }
    /// Do something with a file of a file system. When the time is over, the one that took the most of it is left out from
    /// then on.
    pub fn run<T: Send + 'static>(&self, device: Device, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let mut state = self.0.borrow_mut();
        if state.silent.contains(&device) || state.is_over() {
            return None;
        }
        let (tell, told) = channel();
        // Nobody listens any more if it took too long.
        let job = Box::new(move || drop(tell.send(work())));
        let thread = match state.threads.entry(device) {
            Entry::Occupied(thread) => thread.into_mut(),
            Entry::Vacant(place) => place.insert(start()?),
        };
        thread.send(job).ok()?;
        let mut value = None;
        while value.is_none() && !state.is_over() {
            let begun = Instant::now();
            let answer = told.recv_timeout(WAIT);
            *state.waited.entry(device).or_default() += begun.elapsed();
            match answer {
                Ok(answer) => value = Some(answer),
                Err(RecvTimeoutError::Disconnected) => {
                    state.leave(device);
                    return None;
                }
                Err(RecvTimeoutError::Timeout) if crate::follow::is_ending() => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        if state.is_over() {
            let slowest = state.waited.iter().max_by_key(|(_, waited)| **waited).map(|(&device, _)| device);
            state.leave(slowest.unwrap_or(device));
        }
        value
    }
}
/// A thread, which ends with strace. Signals are for the one that waits for the programs.
fn start() -> Option<Sender<Job>> {
    use bu_sys::signal::{sigprocmask, SIG_BLOCK, SIG_SETMASK};
    let (ask, jobs) = channel::<Job>();
    let mut old = 0;
    let is_blocked = sigprocmask(SIG_BLOCK, Some(&u64::MAX), Some(&mut old)).is_ok();
    let thread = std::thread::Builder::new().spawn(move || jobs.into_iter().for_each(|job| job()));
    if is_blocked {
        let _ = sigprocmask(SIG_SETMASK, Some(&old), None);
    }
    thread.is_ok().then_some(ask)
}

/// A file that the helper reads.
pub struct Remote {
    pub file: std::sync::Arc<File>,
    pub device: Device,
    pub size: u64,
    pub helper: Helper,
}
impl Remote {
    #[cfg(test)]
    pub fn again(&self) -> Self {
        Self { file: self.file.clone(), helper: self.helper.clone(), ..*self }
    }
    /// What is at a place of the file, in parts, so that a signal can end strace between them.
    pub fn read(&self, offset: u64, length: usize) -> Option<Vec<u8>> {
        const PART: usize = 1 << 20;
        let mut bytes = Vec::new();
        while bytes.len() < length {
            let (file, at) = (self.file.clone(), offset.checked_add(bytes.len() as u64)?);
            let count = PART.min(length - bytes.len());
            let read = move || {
                let mut part = vec![0; count];
                std::os::unix::fs::FileExt::read_exact_at(&*file, &mut part, at).ok().map(|()| part)
            };
            bytes.extend(self.helper.run(self.device, read)??);
        }
        Some(bytes)
    }
}
