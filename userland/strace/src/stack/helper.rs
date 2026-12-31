//! A thread that reads the files of the traced programs for strace, which waits for it only so long. A program can be the
//! server of the file system that its own files are on, and it does not answer while strace has stopped it.
use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::File;
use std::rc::Rc;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

/// How often strace looks for a signal that ends it while it waits, and how many times it does.
const WAIT: Duration = Duration::from_millis(50);
const TRIES: u32 = 60;

/// The device of a file system: its major and its minor number.
pub type Device = (u64, u64);
type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    thread: Option<Sender<Job>>,
    /// The file systems that did not answer.
    silent: HashSet<Device>,
}
#[derive(Clone, Default)]
pub struct Helper(Rc<RefCell<State>>);
impl Helper {
    /// Do something with a file of a file system, or give up on all that is there.
    pub fn run<T: Send + 'static>(&self, device: Device, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let mut state = self.0.borrow_mut();
        if state.silent.contains(&device) {
            return None;
        }
        let (tell, told) = channel();
        // Nobody listens any more if it took too long.
        let job = Box::new(move || drop(tell.send(work())));
        if state.thread.is_none() {
            state.thread = start();
        }
        state.thread.as_ref()?.send(job).ok()?;
        for _ in 0..TRIES {
            match told.recv_timeout(WAIT) {
                Ok(value) => return Some(value),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if crate::follow::is_ending() => {
                    state.thread = None;
                    return None;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        // The thread stays with that file, and another one does what comes next.
        state.thread = None;
        state.silent.insert(device);
        let (major, minor) = device;
        bu_sys::eprintln!("strace: the file system {major}:{minor} does not answer, so its functions have no names");
        None
    }
}
/// The thread, which ends with strace. Signals are for the one that waits for the programs.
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
    /// What is at a place of the file. The time is for each part, because a disk can be slow.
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
