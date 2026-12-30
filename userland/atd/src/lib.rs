//! atd, which runs the jobs of at(1) and batch(1) when they are due.
//!
//! The daemon is root's and never does what a job says. For each job it starts itself again as a
//! runner, which takes the job's owner from the kernel, becomes that user for good, and turns into the
//! shell. When the shell has ended, a sender does the same and gives the output to sendmail.
//!
//! The mode of the job's file says how far it is (`State`), and changes at three moments: right before
//! the runner turns into the shell, after the shell's end, and, by the file's removal, once sendmail
//! has the output. Whatever ends in between, the next daemon goes on from there: it runs what has not
//! started, and never a job that has. The runner and the shell hold the lock on the file, so a daemon
//! also knows a job that outlived the one before it.
#![forbid(unsafe_code)]
use bu_at::{
    job::{is_address, Head, Mail},
    spool::{self, gone, Entry, Spool, State},
};
use bu_opt::{Arg, Spec};
use bu_sys::signal::{self, Sigaction};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::{fchown, FileExt, MetadataExt, OpenOptionsExt},
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::Path,
    process::{Child, Command, ExitCode, Stdio},
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const NAME: &str = "atd";
const OPTIONS: &[Spec] = &[
    Spec::short_value("load", 'l'),
    Spec::short_value("interval", 'b'),
    Spec::short_only("debug", 'd'),
    Spec::short_only("foreground", 'f'),
    Spec::short_only("once", 's'),
    Spec::new("spool", None, Arg::Required),
    // What the daemon starts for each job, whose file is the standard input. The standard output
    // is the file for its output.
    Spec::new("run", None, Arg::Required),
    Spec::new("send", None, Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: atd [-l LOAD] [-b SECONDS] [-dfs]
Run the jobs of at(1) and batch(1) when they are due.

  -l LOAD     start no batch job while the system's load is LOAD or more (1.5)
  -b SECONDS  start batch jobs at least so long after one another (60)
  -d          write messages to standard error, and stay in the foreground
  -f          stay in the foreground
  -s          start what is due, wait for its end, and exit
  --spool DIR    run the jobs in a folder of your own, as yourself
  -h, --help     show this help
  -V, --version  show the version
";
const PID_FILE: &str = "/run/atd.pid";
/// Whether /run is there and empty each time the system starts.
const HAS_RUN: bool = cfg!(any(target_os = "linux", target_os = "breenix"));
const MAILER: &str = "/usr/sbin/sendmail";
/// The longest sleep while a job waits, because somebody can set the clock.
const LONGEST: Duration = Duration::from_secs(60);
/// The wait before the second try of what did not work. Each later one is twice as long, up to an hour.
const AGAIN: Duration = Duration::from_secs(60);
const RARELY: Duration = Duration::from_secs(3600);
/// How often to look whether a job that outlived its daemon has ended.
const FOLLOW: Duration = Duration::from_secs(5);
/// The exit status of a runner or a sender that will not do better the next time.
const REFUSED: u8 = 3;
/// The file with the time of the last start of a batch job. Where there is no /run, and in a
/// folder of one's own, it is also the lock that keeps a second atd away.
const BATCH: &str = ".batch";

fn bad(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text.into())
}
/// Why a job does not run until somebody changes something.
fn refusal(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, text.into())
}
/// Whether an error is one of ours, and not the system's.
fn is_refusal(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied && e.raw_os_error().is_none()
}
#[derive(Clone, Copy)]
struct Log {
    to_error: bool,
}
impl Log {
    fn say(self, text: &str) {
        let tag = format!("{NAME}[{}]", std::process::id());
        // LOG_CRON | LOG_INFO. macOS forgets messages below LOG_NOTICE soon.
        let priority = if cfg!(target_os = "macos") { 77 } else { 78 };
        if self.to_error || bu_syslog::local(priority, tag.as_bytes(), text.as_bytes()).is_err() {
            // One write, because the runners have the same standard error.
            let line = format!("{NAME}: {text}\n");
            bu_sys::eprint!("{line}");
        }
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    // Whoever started this may have left files open, and no job may get at them. Nothing here has
    // opened one yet.
    let closed = bu_sys::accounts::session::close_from(3);
    let args: Vec<_> = argv.skip(1).collect();
    let diagnostics = bu_diag::Diagnostics(NAME);
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => return diagnostics.usage_os(&e, 1),
    };
    let value = |name| parsed.options.iter().rev().find(|o| o.name == name).and_then(|o| o.value);
    let has = |name| parsed.options.iter().any(|o| o.name == name);
    if has("help") {
        return diagnostics.help(HELP, 0);
    }
    if has("version") {
        return diagnostics.version(env!("CARGO_PKG_VERSION"), 0);
    }
    if !parsed.operands.is_empty() {
        return diagnostics.usage("it takes no operands", 1);
    }
    if let Err(e) = closed {
        return diagnostics.error(bu_diag::labeled("cannot close the files of the caller", e), 1);
    }
    let part = value("run").map(|name| (name, true)).or(value("send").map(|name| (name, false)));
    if let Some((name, runs)) = part {
        let log = Log { to_error: has("debug") };
        let done = if runs { run(name, value("spool").is_some()) } else { send(name) };
        let Err(e) = done else {
            return ExitCode::SUCCESS;
        };
        let what = if is_refusal(&e) { " does not run" } else { "" };
        log.say(&format!("{}{what}: {}", name.display(), bu_diag::file_error(&e)));
        return if is_refusal(&e) { REFUSED.into() } else { ExitCode::FAILURE };
    }
    let result = settings(value("load"), value("interval")).and_then(|(load, interval)| {
        if value("spool").is_none() && bu_sys::user_ids() != (0, 0) {
            return Err(bad("only root can run the system's jobs (your own: --spool DIR)"));
        }
        bu_sys::ignore_sigpipe()?;
        let log = Log { to_error: has("debug") || value("spool").is_some() };
        let spool = Spool::prepare(value("spool"))?;
        let lock = only(&spool)?;
        if !has("once") && !has("foreground") && !has("debug") {
            // The daemon takes the lock again for itself.
            drop(lock);
            return detach(&args).map(|()| true);
        }
        let daemon = Daemon::new(spool, log, load, interval, lock)?;
        if has("once") {
            daemon.once()
        } else {
            daemon.serve()
        }
    });
    match result {
        // The log has what was wrong with a job.
        Ok(false) => ExitCode::FAILURE,
        Ok(true) => ExitCode::SUCCESS,
        Err(e) => diagnostics.error(e, 1),
    }
}
fn settings(load: Option<&OsStr>, interval: Option<&OsStr>) -> io::Result<(f64, Duration)> {
    let load = match load {
        None => 1.5,
        Some(text) => (text.to_str().and_then(|text| text.parse().ok()))
            .filter(|load: &f64| load.is_finite() && *load > 0.0)
            .ok_or_else(|| bad(format!("invalid load: {}", bu_diag::option_value(text))))?,
    };
    let interval = match interval {
        None => 60,
        Some(text) => (text.to_str().and_then(|text| text.parse::<u32>().ok()))
            .filter(|seconds| *seconds > 0)
            .ok_or_else(|| bad(format!("invalid interval: {}", bu_diag::option_value(text))))?,
    };
    Ok((load, Duration::from_secs(interval.into())))
}
/// Hold the lock that keeps a second atd away, also one that runs only once: they would start
/// batch jobs side by side.
fn only(spool: &Spool) -> io::Result<File> {
    let has_pid = HAS_RUN && !spool.is_private;
    let path = if has_pid { PID_FILE.into() } else { spool.dir.join(BATCH) };
    let mut file = kept(&path, if has_pid { 0o644 } else { 0o600 })?;
    if let Err(e) = bu_sys::lock_exclusive(file.as_fd()) {
        if e.kind() != io::ErrorKind::WouldBlock {
            return Err(bu_diag::labeled(path.display(), e));
        }
        if !has_pid {
            return Err(bad("another one runs already for this folder"));
        }
        let mut other = String::new();
        let _ = file.read_to_string(&mut other);
        return Err(bad(format!("another one runs already, with process ID {}", other.trim())));
    }
    if has_pid {
        file.set_len(0)?;
        writeln!(file, "{}", std::process::id())?;
    }
    Ok(file)
}
/// Open a file of the daemon's own, and make it if it is not there.
fn kept(path: &Path, mode: u32) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false).mode(mode);
    let opened = options.custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32).open(path);
    opened.map_err(|e| bu_diag::labeled(path.display(), e))
}
fn detach(args: &[OsString]) -> io::Result<()> {
    let mut daemon = bu_sys::again(NAME)?;
    daemon.arg("-f").args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if !args.iter().any(|arg| arg.as_encoded_bytes().starts_with(b"--s")) {
        daemon.current_dir("/");
    }
    bu_sys::launch::new_session(&mut daemon, false);
    daemon.spawn().map(drop)
}
fn now() -> io::Result<Duration> {
    SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)
}
/// The load of the last minute.
fn load() -> io::Result<f64> {
    bu_proc::Proc::new("/").loadavg().map(|load| load.averages[0])
}

/// What the daemon and the threads that wait for its jobs know together, by the names of the files.
#[derive(Default)]
struct Known {
    /// The jobs that a thread has.
    active: BTreeSet<String>,
    /// What did not work: how often it was tried, and when it is again.
    later: BTreeMap<String, (u32, Instant)>,
    /// The files that were refused, each of which the log tells of once.
    refused: BTreeSet<String>,
    /// The jobs that outlived the atd before this one, and that this one has seen running.
    followed: BTreeSet<String>,
    has_failed: bool,
    is_once: bool,
}

struct Daemon {
    spool: Spool,
    log: Log,
    load: f64,
    interval: Duration,
    /// The file with the time of the last batch job, and that time.
    batch: (File, Option<Duration>),
    known: Arc<Mutex<Known>>,
    says_load: bool,
    workers: Vec<JoinHandle<()>>,
    _lock: File,
}
impl Daemon {
    fn new(spool: Spool, log: Log, load: f64, interval: Duration, lock: File) -> io::Result<Self> {
        let mut file = kept(&spool.dir.join(BATCH), 0o600)?;
        let mut text = String::new();
        // Whatever else is in it is no time.
        let _ = file.read_to_string(&mut text);
        let last = text.trim().parse().ok().map(Duration::from_millis);
        Ok(Self {
            spool,
            log,
            load,
            interval,
            batch: (file, last),
            known: Default::default(),
            says_load: true,
            workers: Vec::new(),
            _lock: lock,
        })
    }
    /// Start what is due, and wait for its end. The answer says whether all went well.
    fn once(mut self) -> io::Result<bool> {
        if let Ok(mut known) = self.known.lock() {
            known.is_once = true;
        }
        self.spool.sweep()?;
        self.round()?;
        for worker in self.workers {
            let _ = worker.join();
        }
        let has_failed = self.known.lock().map_or(true, |known| known.has_failed);
        Ok(!has_failed)
    }
    fn serve(mut self) -> io::Result<bool> {
        // A hangup asks for a look at the spool, as with the original.
        signal::sigaction(signal::SIGHUP, Some(&Sigaction::counted()), None)?;
        let mut pipe = self.spool.listen()?;
        let mut swept = None;
        let mut hangups = 0;
        loop {
            let asked = bu_sys::handlers::caught(signal::SIGHUP);
            if std::mem::replace(&mut hangups, asked) != asked {
                // Somebody has changed something, so each job gets another chance.
                if let Ok(mut known) = self.known.lock() {
                    known.later.clear();
                    known.refused.clear();
                }
            }
            let looked = match swept.is_none_or(|t: Instant| t.elapsed() > Duration::from_secs(3600)) {
                true => self.spool.sweep().map(|()| swept = Some(Instant::now())),
                false => Ok(()),
            };
            let wait = looked.and_then(|()| self.round()).unwrap_or_else(|e| {
                self.log.say(&format!("{}: {}", self.spool.dir.display(), bu_diag::file_error(&e)));
                Some(LONGEST)
            });
            self.workers.retain(|worker| !worker.is_finished());
            // A little later than asked for is not a round too early.
            let wait = wait.map_or(-1, |wait| wait.min(LONGEST).as_millis() as i32 + 1);
            match bu_sys::terminal::poll_inputs(&[pipe.as_fd()], wait) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                _ => (),
            }
            let mut wakes = [0; 4096];
            while pipe.read(&mut wakes).is_ok_and(|n| n > 0) {}
        }
    }
    /// Start what is due. The answer is how long nothing else is, or none when no job waits.
    fn round(&mut self) -> io::Result<Option<Duration>> {
        let mut wait: Option<Duration> = None;
        let mut sooner = |time: Duration| wait = Some(wait.map_or(time, |wait| wait.min(time)));
        let mut load_now = None;
        let jobs = self.spool.jobs()?;
        if let Ok(mut known) = self.known.lock() {
            let names: BTreeSet<_> = jobs.iter().map(Entry::name).collect();
            known.later.retain(|name, _| names.contains(name));
            known.refused.retain(|name| names.contains(name));
            known.followed.retain(|name| names.contains(name));
        }
        for job in jobs {
            let name = job.name();
            let now = now()?;
            if job.state == State::Waiting {
                let due = Duration::from_secs(job.minute * 60);
                if due > now {
                    sooner(due - now);
                    continue;
                }
            }
            if let Ok(known) = self.known.lock() {
                if known.active.contains(&name) || known.refused.contains(&name) {
                    continue;
                }
                if let Some((_, at)) = known.later.get(&name) {
                    let left = at.saturating_duration_since(Instant::now());
                    if !left.is_zero() {
                        sooner(left);
                        continue;
                    }
                }
            }
            if job.state == State::Waiting && job.is_batch() {
                // A clock that was set back does not hold them up.
                let since = self.batch.1.and_then(|last| now.checked_sub(last));
                let left = since.map_or(Duration::ZERO, |since| self.interval.saturating_sub(since));
                if !left.is_zero() {
                    sooner(left);
                    continue;
                }
                if !self.is_quiet(load_now.get_or_insert_with(load), &job) {
                    sooner(self.interval);
                    continue;
                }
            }
            match self.take(&job) {
                Ok(true) if job.state == State::Waiting && job.is_batch() => {
                    self.batch.1 = Some(now);
                    // Without the file the next atd would not know, and that delays nothing.
                    let text = format!("{:<20}\n", now.as_millis());
                    let _ = self.batch.0.write_all_at(text.as_bytes(), 0);
                }
                Ok(true) => (),
                // Another program has it, such as the shell of a job that outlived its daemon.
                Ok(false) => {
                    if let Ok(mut known) = self.known.lock() {
                        known.followed.insert(name);
                    }
                    sooner(FOLLOW);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => {
                    let work = self.work(&job);
                    if e.kind() == io::ErrorKind::PermissionDenied {
                        self.log.say(&format!("{name} does not run: {}", bu_diag::file_error(&e)));
                        work.refuse();
                    } else {
                        work.again(&bu_diag::file_error(&e));
                        sooner(AGAIN);
                    }
                }
            }
        }
        Ok(wait)
    }
    /// Whether the system has little to do. A load that nobody knows is none that is low.
    fn is_quiet(&mut self, load: &io::Result<f64>, job: &Entry) -> bool {
        match load {
            Ok(load) => *load < self.load,
            Err(e) => {
                if std::mem::take(&mut self.says_load) {
                    let why = bu_diag::file_error(e);
                    self.log.say(&format!("job {} waits, because the load of the system is unknown: {why}", job.number));
                }
                false
            }
        }
    }
    fn work(&self, job: &Entry) -> Work {
        Work { spool: self.spool.clone(), log: self.log, job: job.clone(), known: Arc::clone(&self.known) }
    }
    /// Start a job, or go on with one that has started. False says that another program has it.
    fn take(&mut self, job: &Entry) -> io::Result<bool> {
        let (file, uid) = spool::open(&self.spool.path(job))?;
        match bu_sys::lock_exclusive(file.as_fd()) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            locked => locked?,
        }
        // Another atd may have had it until now.
        let state = State::read(&file)?;
        let work = self.work(job);
        let started = match state {
            State::Waiting => Some(work.start(&file, uid)?),
            _ => None,
        };
        if let Ok(mut known) = self.known.lock() {
            known.active.insert(job.name());
        }
        self.workers.push(std::thread::spawn(move || {
            let done = match started {
                Some((child, output)) => work.wait(child, &file, output),
                None => work.resume(state, &file),
            };
            // Until then nobody else may have the job.
            drop(file);
            if let Err(e) = done {
                work.again(&bu_diag::file_error(&e));
            }
            if let Ok(mut known) = work.known.lock() {
                known.active.remove(&work.job.name());
            }
            // The daemon looks when the next thing is to do.
            work.spool.wake();
        }));
        Ok(true)
    }
}

/// One job, for the thread that brings it to its end.
struct Work {
    spool: Spool,
    log: Log,
    job: Entry,
    known: Arc<Mutex<Known>>,
}
impl Work {
    fn refuse(&self) {
        if let Ok(mut known) = self.known.lock() {
            known.refused.insert(self.job.name());
            known.has_failed = true;
        }
    }
    /// Nothing of the job is lost, and what did not work is tried later.
    fn again(&self, why: &str) {
        let Ok(mut known) = self.known.lock() else {
            return;
        };
        known.has_failed = true;
        if known.is_once {
            return self.log.say(&format!("job {}: {why}. It stays for the next atd", self.job.number));
        }
        let (tries, at) = known.later.entry(self.job.name()).or_insert((0, Instant::now()));
        let wait = AGAIN.saturating_mul(1 << (*tries).min(6)).min(RARELY);
        *tries += 1;
        *at = Instant::now() + wait;
        self.log.say(&format!("job {}: {why}. The next try is in {} seconds", self.job.number, wait.as_secs()));
    }
    /// The program again, for one part of the work with this job.
    fn part(&self, option: &str, file: &File) -> io::Result<Command> {
        let mut part = bu_sys::again(NAME)?;
        part.env_clear().stdin(file.try_clone()?);
        if self.log.to_error {
            part.arg("-d");
        } else {
            part.stderr(Stdio::null());
        }
        if self.spool.is_private {
            // Its folder is here already.
            part.arg("--spool=.");
        } else {
            part.current_dir("/");
            bu_sys::launch::new_session(&mut part, false);
        }
        part.arg(option).arg(self.job.name());
        Ok(part)
    }
    /// Start the runner. In a folder of one's own the output goes where atd's own goes, and
    /// otherwise into a file.
    fn start(&self, file: &File, uid: u32) -> io::Result<(Child, Option<File>)> {
        let mut runner = self.part("--run", file)?;
        let output = match self.spool.is_private {
            true => None,
            false => {
                let path = self.spool.output(&self.job);
                // A try before this one can have left it.
                gone(fs::remove_file(&path))?;
                let output = File::options().read(true).append(true).create_new(true).mode(0o600).open(&path)?;
                // /dev/stdout is this file for the job.
                fchown(&output, Some(uid), None)?;
                runner.stdout(output.try_clone()?);
                Some(output)
            }
        };
        let whose = if self.spool.is_private { String::new() } else { format!(" of user ID {uid}") };
        self.log.say(&format!("job {}{whose} starts", self.job.number));
        Ok((runner.spawn()?, output))
    }
    /// Wait for the runner, which is the shell by then.
    fn wait(&self, mut child: Child, file: &File, output: Option<File>) -> io::Result<()> {
        let status = child.wait()?;
        if State::read(file)? == State::Waiting {
            if output.is_some() {
                gone(fs::remove_file(self.spool.output(&self.job)))?;
            }
            if status.code() == Some(REFUSED.into()) {
                self.refuse();
                return Ok(());
            }
            return Err(io::Error::other("it did not start"));
        }
        if let Some(signal) = status.signal() {
            self.tell(output.as_ref(), &format!("signal {signal} ended the job"))?;
        }
        self.end(file, output)
    }
    /// Go on with a job that had started before this atd did, and whose shell is gone.
    fn resume(&self, state: State, file: &File) -> io::Result<()> {
        let path = self.spool.output(&self.job);
        let output = match self.spool.is_private {
            true => None,
            false => {
                let mut options = File::options();
                options.read(true).append(true).mode(0o600).custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
                // Linux lets not even root open another user's file in such a folder when the call
                // could also make it (protected_regular), so these are two.
                let output = options.open(&path).or_else(|e| match e.kind() {
                    io::ErrorKind::NotFound => options.create_new(true).open(&path),
                    _ => Err(e),
                })?;
                fchown(&output, Some(file.metadata()?.uid()), None)?;
                Some(output)
            }
        };
        if state == State::Ended {
            return self.finish(file, output);
        }
        // One that this atd saw running has ended on its own.
        if !self.known.lock().is_ok_and(|known| known.followed.contains(&self.job.name())) {
            self.tell(output.as_ref(), "atd or the system stopped while the job ran")?;
        }
        self.end(file, output)
    }
    /// Tell the log and the job's owner that it may have ended too early.
    fn tell(&self, output: Option<&File>, what: &str) -> io::Result<()> {
        let what = format!("{what}, so it may not have done all of its work. It does not run again.");
        self.log.say(&format!("job {}: {what}", self.job.number));
        output.map_or(Ok(()), |mut output| output.write_all(format!("\natd: {what}\n").as_bytes()))
    }
    fn end(&self, file: &File, output: Option<File>) -> io::Result<()> {
        if let Some(output) = &output {
            output.sync_all()?;
            self.spool.sync()?;
        }
        State::Ended.write(file)?;
        self.finish(file, output)
    }
    /// Give the output to sendmail, and then remove the job.
    fn finish(&self, file: &File, output: Option<File>) -> io::Result<()> {
        if let Some(output) = &output {
            let status = self.part("--send", file)?.stdout(output.try_clone()?).spawn()?.wait()?;
            if status.code() == Some(REFUSED.into()) {
                self.refuse();
                return Ok(());
            }
            if !status.success() {
                return Err(io::Error::other("its output was not sent"));
            }
        }
        // Its owner may have removed it with atrm.
        gone(fs::remove_file(self.spool.path(&self.job)))?;
        if output.is_some() {
            gone(fs::remove_file(self.spool.output(&self.job)))?;
        }
        self.spool.sync()
    }
}

/// The job whose file is the standard input, and what its first lines say.
fn given(name: &OsStr) -> io::Result<(Entry, File, Head)> {
    let job = Entry::parse(name).ok_or_else(|| bad("this is no job"))?;
    let file = bu_sys::stdin_file()?;
    let uid = match spool::verify(&file) {
        // Its owner took it back while it ran, and the daemon has it open since before.
        Err(e) if e.kind() == io::ErrorKind::NotFound && State::read(&file)? != State::Waiting => {
            file.metadata()?.uid()
        }
        uid => uid?,
    };
    // The shell shares the place in the file, which has to stay at its start.
    let mut start = [0; 1024];
    let length = file.read_at(&mut start, 0)?;
    let head = Head::parse(&start[..length]).filter(|head| head.uid == uid && is_address(bu_sys::os_str(&head.to)));
    Ok((job, file, head.ok_or_else(|| refusal("its head is damaged"))?))
}
/// The runner: become the job's owner, and then the shell that reads the job.
///
/// The shell gets nothing from the daemon but the standard streams. The job's own text brings the
/// environment, the mask, and the folder.
fn run(name: &OsStr, is_private: bool) -> io::Result<()> {
    let (job, file, head) = given(name)?;
    let nice = job.nice();
    if nice > 0 {
        use bu_sys::process::{getpriority, setpriority, Scope};
        let before = getpriority(Scope::Process, 0)?;
        setpriority(Scope::Process, 0, (before + nice).min(19))?;
    }
    let mut shell = Command::new("/bin/sh");
    shell.arg0("sh").env_clear();
    if is_private {
        if bu_sys::user_ids() != (head.uid, head.uid) {
            return Err(refusal("this is somebody else's"));
        }
    } else {
        become_owner(&head)?;
        shell.current_dir("/").stderr(io::stdout().as_fd().try_clone_to_owned()?);
    }
    // From here on the job counts as started. The next call is the one that makes it so.
    State::Started.write(&file)?;
    let error = shell.exec();
    State::Waiting.write(&file)?;
    Err(bu_diag::labeled("/bin/sh", error))
}
/// Take the user ID and the groups of a job's owner, and give up root for good. The groups are
/// those that the account has now. The one that the job was made with is its first if the account
/// still has it. An account that is not the one of then gets nothing of the job.
fn become_owner(head: &Head) -> io::Result<()> {
    let (uid, gid) = (head.uid, head.gid);
    use bu_sys::process::{setresgid, setresuid, take_account_groups};
    if bu_sys::user_ids() != (0, 0) {
        return Err(bad("only root can run another account's job"));
    }
    let shown = bu_diag::option_value(bu_sys::os_str(&head.account));
    let fits = bu_sys::accounts::user(&head.account).is_some_and(|user| user.uid == uid);
    let account = bu_sys::identity::session::account_by_uid(Path::new("/"), uid)
        // The name is an OsString, and on Breenix a String.
        .filter(|account| fits && AsRef::<OsStr>::as_ref(&account.name).as_encoded_bytes() == head.account)
        .ok_or_else(|| refusal(format!("user ID {uid} is not the account {shown} any more")))?;
    let first = if account.groups.contains(&gid) { gid } else { account.gid };
    let name: &OsStr = account.name.as_ref();
    take_account_groups(name.as_encoded_bytes(), first, &account.groups)?;
    setresgid(first, first, first)?;
    setresuid(uid, uid, uid)?;
    if bu_sys::user_ids() != (uid, uid)
        || (bu_sys::real_gid(), bu_sys::effective_gid()) != (first, first)
        || uid != 0 && setresuid(uid, 0, uid).is_ok()
    {
        return Err(bad("the user and group IDs did not change"));
    }
    Ok(())
}
/// The sender: give the output, which is the file on the standard output, to sendmail as the job's
/// owner. sendmail then writes to nothing that the owner cannot.
fn send(name: &OsStr) -> io::Result<()> {
    let (job, _, head) = given(name)?;
    become_owner(&head)?;
    let output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    if head.mail == Mail::Never || output.metadata()?.len() == 0 && head.mail == Mail::Output {
        return Ok(());
    }
    let mut sender = Command::new(MAILER)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .arg("-i")
        .arg(bu_sys::os_str(&head.to))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| bu_diag::labeled(MAILER, e))?;
    let written = sender.stdin.take().map_or(Ok(()), |mut input| -> io::Result<()> {
        write!(input, "Subject: Output from your job {:8}\nTo: ", job.number)?;
        input.write_all(&head.to)?;
        input.write_all(b"\n\n")?;
        // The place in the file is the job's, so this counts its own.
        let (mut part, mut at) = (vec![0; 1 << 16], 0);
        loop {
            let length = output.read_at(&mut part, at)?;
            if length == 0 {
                return Ok(());
            }
            input.write_all(&part[..length])?;
            at += length as u64;
        }
    });
    let status = sender.wait()?;
    written?;
    match status.success() {
        true => Ok(()),
        false => Err(bad("sendmail did not take its output")),
    }
}
