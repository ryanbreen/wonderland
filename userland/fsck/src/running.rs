//! The checkers that run, several at once where their disks differ.
use crate::{
    joined, minix, say,
    volume::{turning, Volume},
};
use bu_sys::{
    handlers::caught,
    process::{kill, reap, Usage},
    signal::{sigaction, Sigaction, SIGINT, SIGTERM, SIGUSR1},
};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, TryLockError},
    io::{Error, Result, Write},
    os::unix::{ffi::OsStrExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

/// How often to look whether a signal came.
const LOOK: Duration = Duration::from_millis(100);
/// How long a checker runs before it is told to show its progress. A signal that
/// comes before the checker waits for it would end the checker.
const SETTLED: Duration = Duration::from_secs(1);
/// Where fsck(8) says that the locks are.
const LOCKS: &str = "/run/fsck";

/// What the command line asks for that goes for every checker.
pub struct Way {
    pub words: Vec<OsString>,
    pub preview: bool,
    pub verbose: bool,
    /// One checker at a time.
    pub serial: bool,
    /// The descriptor of -C.
    pub progress: Option<i32>,
    /// Where the statistics go. Those for another program have no words.
    pub report: Option<Report>,
    /// Keep other runs off the disk.
    pub lock: bool,
}
pub enum Report {
    Text,
    Fields(File),
}

struct Job {
    /// A checker that is only shown has none.
    pid: Option<u32>,
    volume: Volume,
    start: Instant,
    shows: bool,
    lock: Option<Lock>,
}
/// A lock that stands until this is dropped.
struct Lock {
    path: PathBuf,
    _file: File,
}
struct Done {
    pid: u32,
    end: Result<(ExitStatus, Usage)>,
}
/// The most memory that this program had at a time, in KiB, where proc(5) says it.
fn memory() -> i64 {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:"));
    let size = line.and_then(|l| l.trim().strip_suffix("kB")?.trim().parse().ok());
    size.unwrap_or(0)
}
pub struct Runner<'a, W: Write> {
    way: &'a Way,
    out: &'a mut W,
    /// The most checkers at once.
    most: usize,
    /// Whether to take no notice of the disks.
    all: bool,
    jobs: Vec<Job>,
    ends: (Sender<Done>, Receiver<Done>),
    /// When the last checker ended that showed its progress.
    freed: Instant,
    status: u8,
    canceled: bool,
}
impl<'a, W: Write> Runner<'a, W> {
    pub fn new(way: &'a Way, out: &'a mut W) -> Result<Self> {
        for sig in [SIGINT, SIGTERM] {
            sigaction(sig, Some(&Sigaction::counted()), None)?;
        }
        let most = std::env::var("FSCK_MAX_INST").ok();
        Ok(Self {
            way,
            out,
            most: most
                .and_then(|n| n.parse().ok())
                .filter(|&n| n > 0)
                .unwrap_or(usize::MAX),
            all: std::env::var_os("FSCK_FORCE_ALL_PARALLEL").is_some(),
            jobs: Vec::new(),
            ends: channel(),
            freed: Instant::now(),
            status: 0,
            canceled: false,
        })
    }
    /// Check these volumes, and wait for the last of them.
    pub fn pass(&mut self, mut volumes: Vec<Volume>) -> Result<()> {
        while !self.heed() {
            // One on a disk that is busy lets those behind it go first.
            let Some(next) = volumes.iter().position(|v| self.free(v)) else {
                if self.jobs.is_empty() {
                    break;
                }
                self.wait()?;
                continue;
            };
            let volume = volumes.remove(next);
            self.start(volume)?;
        }
        while !self.jobs.is_empty() {
            self.wait()?;
        }
        Ok(())
    }
    /// Whether the user ended the run. Then the checkers that run hear of it.
    fn heed(&mut self) -> bool {
        if !self.canceled && caught(SIGINT) + caught(SIGTERM) > 0 {
            self.canceled = true;
            for pid in self.jobs.iter().filter_map(|job| job.pid) {
                let _ = kill(pid as i32, SIGTERM);
            }
        }
        self.canceled
    }
    /// The statuses of all checkers together.
    pub fn end(self) -> u8 {
        self.status
    }
    /// Whether this volume can be checked beside those that are.
    fn free(&self, volume: &Volume) -> bool {
        self.jobs.is_empty()
            || !self.way.serial
                && self.jobs.len() < self.most
                && !volume.built_in()
                && (self.all
                    || self.jobs.iter().all(|job| {
                        let disks = volume.disk.zip(job.volume.disk);
                        disks.is_some_and(|(one, other)| one != other)
                    }))
    }
    fn start(&mut self, volume: Volume) -> Result<()> {
        let tool = joined("fsck.", &volume.kind);
        let mut words = self.way.words.clone();
        let mut shows = false;
        if let Some(fd) = self.way.progress.filter(|_| volume.shows()) {
            shows = self.jobs.iter().all(|job| !job.shows);
            if shows {
                words.push(format!("-C{fd}").into());
            } else if fd != 0 {
                // It waits for a signal that says to begin.
                words.push(format!("-C-{fd}").into());
            }
        }
        if self.way.preview || self.way.verbose {
            let place = volume.checker.clone();
            let place = place.unwrap_or_else(|| Path::new("/usr/sbin").join(&tool));
            let out = &mut self.out;
            out.write_all(b"[")?;
            out.write_all(place.as_os_str().as_bytes())?;
            write!(out, " ({}) -- ", self.jobs.len() + 1)?;
            out.write_all(volume.place.as_bytes())?;
            out.write_all(b"] ")?;
            for word in std::iter::once(&tool).chain(&words).chain([&volume.path]) {
                out.write_all(word.as_bytes())?;
                out.write_all(b" ")?;
            }
            writeln!(out)?;
        }
        self.out.flush()?;
        let mut lock = None;
        if self.way.lock && !self.way.preview {
            lock = self.lock(&volume)?;
            if self.canceled {
                return Ok(());
            }
        }
        // A name must not pass for an option.
        let end = volume
            .path
            .as_bytes()
            .starts_with(b"-")
            .then(|| "--".into());
        let last = end.into_iter().chain([volume.path.clone()]);
        let start = Instant::now();
        let mut pid = None;
        if self.way.preview {
            // It takes its place among the jobs, which decides the number of the next.
        } else if volume.built_in() {
            let Some(words) = minix(&words) else {
                self.status |= 16;
                return Ok(());
            };
            let busy =
                || bu_sys::shell::times().map_or([0.; 2], |[user, system, ..]| [user, system]);
            let before = busy();
            let status = fsck_minix::execute(std::iter::once(tool).chain(words).chain(last));
            self.status |= status;
            let after = busy();
            let busy = [after[0] - before[0], after[1] - before[1]];
            return self.report(&volume.path, status, memory(), start, busy);
        } else {
            let place = volume.checker.clone().unwrap_or_else(|| tool.into());
            let child = match Command::new(&place).args(words).args(last).spawn() {
                Ok(child) => child,
                Err(e) => {
                    let text = bu_diag::file_error(&e);
                    say(&[
                        place.as_os_str().as_bytes(),
                        b": execute failed: ",
                        text.as_bytes(),
                    ])?;
                    self.status |= 8;
                    return Ok(());
                }
            };
            let own = child.id();
            pid = Some(own);
            let ends = self.ends.0.clone();
            thread::spawn(move || {
                let end = reap(child);
                let pid = own;
                let _ = ends.send(Done { pid, end });
            });
        }
        self.jobs.push(Job {
            pid,
            volume,
            start,
            shows,
            lock,
        });
        Ok(())
    }
    /// Wait for one of the checkers to end, and see to what else is due.
    fn wait(&mut self) -> Result<()> {
        if self.way.preview {
            self.jobs.remove(0);
            return Ok(());
        }
        let done = loop {
            match self.ends.1.recv_timeout(LOOK) {
                Ok(done) => break done,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => unreachable!("a sender is in self"),
            }
            self.heed();
            self.pass_on();
        };
        let Some(at) = self.jobs.iter().position(|job| job.pid == Some(done.pid)) else {
            return Ok(());
        };
        let job = self.jobs.remove(at);
        if job.shows {
            self.freed = Instant::now();
        }
        let (end, usage) = done.end?;
        let status = match (end.code(), end.signal()) {
            (Some(code), _) => code as u8,
            // The user ended it, and what was wrong is wrong still.
            (_, Some(SIGINT)) => 4,
            (_, signal) => {
                let path = job.volume.path.as_bytes();
                say(&[
                    b"Warning... ",
                    joined("fsck.", &job.volume.kind).as_bytes(),
                    b" for device ",
                    path,
                    format!(" exited with signal {}.", signal.unwrap_or(0)).as_bytes(),
                ])?;
                8
            }
        };
        self.status |= status;
        let seconds = |[whole, part]: [i64; 2]| whole as f64 + part as f64 / 1e6;
        let busy = [seconds(usage.user), seconds(usage.system)];
        self.report(&job.volume.path, status, usage.maxrss, job.start, busy)?;
        if let Some(lock) = job.lock.filter(|_| self.way.verbose) {
            writeln!(self.out, "Unlocking {}.", lock.path.display())?;
            self.out.flush()?;
        }
        Ok(())
    }
    /// Let the next checker show its progress when the one that did has ended.
    fn pass_on(&mut self) {
        if self.way.progress.is_none()
            || self.jobs.iter().any(|job| job.shows)
            || self.freed.elapsed() < SETTLED
        {
            return;
        }
        let next = self.jobs.iter_mut().find(|job| job.volume.shows());
        if let Some(job) = next.filter(|job| job.start.elapsed() >= SETTLED) {
            job.shows = job.pid.is_some_and(|pid| kill(pid as i32, SIGUSR1).is_ok());
        }
    }
    fn report(
        &mut self,
        path: &OsStr,
        status: u8,
        most: i64,
        start: Instant,
        busy: [f64; 2],
    ) -> Result<()> {
        let real = start.elapsed().as_secs_f64();
        let [user, system] = busy;
        match &self.way.report {
            None => Ok(()),
            Some(Report::Text) => {
                self.out.write_all(path.as_bytes())?;
                write!(self.out, ": status {status}, rss {most}, real {real:.6}, ")?;
                writeln!(self.out, "user {user:.6}, sys {system:.6}")?;
                self.out.flush()
            }
            Some(Report::Fields(file)) => {
                let mut file = file;
                let fields = format!(" {status} {most} {real:.6} {user:.6} {system:.6}\n");
                file.write_all(&[path.as_bytes(), fields.as_bytes()].concat())
            }
        }
    }
    /// Wait for the lock on the disk under this volume. Checks at the same time
    /// slow each other down only on a disk that turns, so another needs none.
    fn lock(&mut self, volume: &Volume) -> Result<Option<Lock>> {
        let Some(mut name) = volume.disk.and_then(turning) else {
            return Ok(None);
        };
        name.push(".lock");
        self.hold(Path::new(LOCKS).join(name))
    }
    /// Wait until no other run holds this lock. There is none for a run that was
    /// ended meanwhile, also when the lock came free just then.
    fn hold(&mut self, path: PathBuf) -> Result<Option<Lock>> {
        let opened = fs::create_dir_all(path.parent().unwrap_or(&path))
            .and_then(|()| File::options().create(true).append(true).open(&path));
        let file = opened.map_err(|e| {
            let text = bu_diag::file_error(&e);
            Error::new(e.kind(), format!("{}: {text}", path.display()))
        })?;
        if self.way.verbose {
            write!(self.out, "Locking disk by {} ... ", path.display())?;
            self.out.flush()?;
        }
        let mut waits = false;
        loop {
            let locked = file.try_lock();
            if self.heed() {
                return Ok(None);
            }
            match locked {
                Ok(()) => break,
                Err(TryLockError::Error(e)) => return Err(e),
                Err(TryLockError::WouldBlock) => {}
            }
            if self.way.verbose && !std::mem::replace(&mut waits, true) {
                write!(self.out, "(waiting) ")?;
                self.out.flush()?;
            }
            thread::sleep(LOOK);
        }
        if self.way.verbose {
            writeln!(self.out, "succeeded.")?;
            self.out.flush()?;
        }
        Ok(Some(Lock { path, _file: file }))
    }
}

#[test]
fn a_lock_that_comes_free_after_the_run_was_ended_starts_nothing() {
    let way = Way {
        words: Vec::new(),
        preview: false,
        verbose: false,
        serial: false,
        progress: None,
        report: None,
        lock: true,
    };
    let path = std::env::temp_dir().join(format!("fsck-lock-{}", std::process::id()));
    let other = File::create(&path).unwrap();
    other.lock().unwrap();
    let mut out = Vec::new();
    let mut runner = Runner::new(&way, &mut out).unwrap();
    let ends = thread::spawn(move || {
        // Between two looks at the lock.
        thread::sleep(LOOK / 4);
        kill(std::process::id() as i32, SIGTERM).unwrap();
        drop(other);
    });
    assert!(runner.hold(path.clone()).unwrap().is_none());
    ends.join().unwrap();
    fs::remove_file(path).unwrap();
}
