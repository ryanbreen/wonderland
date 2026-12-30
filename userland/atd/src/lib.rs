//! atd, which runs the jobs of at(1) and batch(1) when they are due.
//!
//! The daemon is root's and never reads what a job says. For each job it starts itself again as
//! a worker, which takes the job's owner from the kernel, becomes that user for good, and only
//! then starts the shell and sends the output.
#![forbid(unsafe_code)]
use bu_at::{
    job::{is_address, Head, Mail},
    spool::{self, Entry, Spool, RUNNING},
};
use bu_opt::{Arg, Spec};
use bu_sys::signal::{self, Sigaction};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::{FileExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::Path,
    process::{Command, ExitCode, Stdio},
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
    // What the daemon starts for each job, which is the worker's standard input.
    Spec::new("run", None, Arg::Required),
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

fn bad(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text.into())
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
            // One write, because the workers have the same standard error.
            let line = format!("{NAME}: {text}\n");
            bu_sys::eprint!("{line}");
        }
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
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
    if let Some(name) = value("run") {
        let log = Log { to_error: has("debug") };
        return match work(name, value("spool").is_some()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                log.say(&format!("job {}: {}", name.display(), bu_diag::file_error(&e)));
                ExitCode::FAILURE
            }
        };
    }
    let result = settings(value("load"), value("interval")).and_then(|(load, interval)| {
        if value("spool").is_none() && bu_sys::user_ids() != (0, 0) {
            return Err(bad("only root can run the system's jobs (your own: --spool DIR)"));
        }
        bu_sys::ignore_sigpipe()?;
        let log = Log { to_error: has("debug") || value("spool").is_some() };
        let spool = Spool::prepare(value("spool"))?;
        let once = has("once");
        if once {
            return Daemon { spool, log, load, interval, ..Daemon::new() }.once();
        }
        let lock = if spool.is_private { None } else { only()? };
        if !has("foreground") && !has("debug") {
            // The daemon takes the lock again for itself.
            drop(lock);
            return detach(&args);
        }
        Daemon { spool, log, load, interval, ..Daemon::new() }.serve()
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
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
/// Hold the lock that keeps a second daemon away.
fn only() -> io::Result<Option<File>> {
    if !HAS_RUN {
        return Ok(None);
    }
    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o644)
        .custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32)
        .open(PID_FILE)
        .map_err(|e| bu_diag::labeled(PID_FILE, e))?;
    if let Err(e) = bu_sys::lock_exclusive(file.as_fd()) {
        if e.kind() != io::ErrorKind::WouldBlock {
            return Err(bu_diag::labeled(PID_FILE, e));
        }
        let mut other = String::new();
        let _ = file.read_to_string(&mut other);
        return Err(bad(format!("another one runs already, with process ID {}", other.trim())));
    }
    file.set_len(0)?;
    writeln!(file, "{}", std::process::id())?;
    Ok(Some(file))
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
fn now() -> io::Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_secs())
}

struct Daemon {
    spool: Spool,
    log: Log,
    load: f64,
    interval: Duration,
    /// When the last batch job started.
    batch: Option<Instant>,
    /// The files of the jobs that this daemon runs.
    active: Arc<Mutex<BTreeSet<String>>>,
    /// The files that were refused, each of which the log tells of once.
    refused: BTreeSet<String>,
    workers: Vec<JoinHandle<()>>,
}
impl Daemon {
    fn new() -> Self {
        Self {
            spool: Spool { dir: Default::default(), is_private: true },
            log: Log { to_error: true },
            load: 0.0,
            interval: LONGEST,
            batch: None,
            active: Default::default(),
            refused: Default::default(),
            workers: Vec::new(),
        }
    }
    fn once(mut self) -> io::Result<()> {
        self.round()?;
        for worker in self.workers {
            let _ = worker.join();
        }
        Ok(())
    }
    fn serve(mut self) -> io::Result<()> {
        // A hangup asks for a look at the spool, as with the original.
        signal::sigaction(signal::SIGHUP, Some(&Sigaction::counted()), None)?;
        let mut pipe = self.spool.listen()?;
        let mut swept = None;
        loop {
            if swept.is_none_or(|t: Instant| t.elapsed() > Duration::from_secs(3600)) {
                self.spool.sweep()?;
                swept = Some(Instant::now());
            }
            let wait = self.round().unwrap_or_else(|e| {
                self.log.say(&format!("{}: {}", self.spool.dir.display(), bu_diag::file_error(&e)));
                Some(LONGEST)
            });
            self.workers.retain(|worker| !worker.is_finished());
            let wait = wait.map_or(-1, |wait| wait.min(LONGEST).as_millis() as i32);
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
        let now = now()?;
        let mut load = None;
        for job in self.spool.jobs()? {
            if job.queue == RUNNING {
                self.clear(&job);
                continue;
            }
            if let Some(left @ 1..) = (job.minute * 60).checked_sub(now) {
                sooner(Duration::from_secs(left));
                continue;
            }
            if job.is_batch() {
                let left = self.batch.map_or(Duration::ZERO, |last| self.interval.saturating_sub(last.elapsed()));
                if !left.is_zero() {
                    sooner(left);
                    continue;
                }
                let load = *load.get_or_insert_with(|| {
                    bu_proc::Proc::new("/proc").loadavg().map_or(0.0, |load| load.averages[0])
                });
                if load >= self.load {
                    sooner(self.interval);
                    continue;
                }
            }
            let name = job.name();
            match self.start(&job) {
                Ok(true) => {
                    if job.is_batch() {
                        self.batch = Some(Instant::now());
                    }
                }
                Ok(false) => (),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    if self.refused.insert(name.clone()) {
                        self.log.say(&format!("{name} does not run: {}", bu_diag::file_error(&e)));
                    }
                }
                Err(e) => {
                    self.log.say(&format!("{name} cannot run now: {}", bu_diag::file_error(&e)));
                    sooner(LONGEST);
                }
            }
        }
        Ok(wait)
    }
    /// Remove a job that ran when its worker was ended, as by a power cut. It does not run twice.
    fn clear(&self, job: &Entry) {
        let name = job.name();
        if self.active.lock().is_ok_and(|active| active.contains(&name)) {
            return;
        }
        let path = self.spool.path(job);
        // The worker holds the lock, and one can have outlived the daemon that started it.
        let ended = spool::open(&path).is_ok_and(|(file, _)| bu_sys::lock_exclusive(file.as_fd()).is_ok());
        if ended && fs::remove_file(path).is_ok() {
            self.log.say(&format!("job {} did not get to its end, and does not run again", job.number));
        }
    }
    /// Start a job. False says that another program was quicker.
    fn start(&mut self, job: &Entry) -> io::Result<bool> {
        let path = self.spool.path(job);
        let (file, uid) = match spool::open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            opened => opened?,
        };
        match bu_sys::lock_exclusive(file.as_fd()) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            locked => locked?,
        }
        let running = Entry { queue: RUNNING, ..job.clone() };
        let (name, held) = (running.name(), self.spool.path(&running));
        if let Ok(mut active) = self.active.lock() {
            active.insert(name.clone());
        }
        let done = |active: &Mutex<BTreeSet<String>>| {
            if let Ok(mut active) = active.lock() {
                active.remove(&name);
            }
        };
        match fs::rename(&path, &held) {
            Err(e) => {
                done(&self.active);
                return if e.kind() == io::ErrorKind::NotFound { Ok(false) } else { Err(e) };
            }
            Ok(()) => (),
        }
        let whose = if self.spool.is_private { String::new() } else { format!(" of user ID {uid}") };
        self.log.say(&format!("job {}{whose} starts", job.number));
        let started = self.worker(job, file).and_then(|mut worker| worker.spawn());
        let mut child = match started {
            Ok(child) => child,
            Err(e) => {
                let _ = fs::rename(&held, &path);
                done(&self.active);
                return Err(e);
            }
        };
        let (active, name) = (Arc::clone(&self.active), name.clone());
        self.workers.push(std::thread::spawn(move || {
            let _ = child.wait();
            // Its owner may have removed it with atrm.
            let _ = fs::remove_file(held);
            if let Ok(mut active) = active.lock() {
                active.remove(&name);
            }
        }));
        Ok(true)
    }
    fn worker(&self, job: &Entry, file: File) -> io::Result<Command> {
        let mut worker = bu_sys::again(NAME)?;
        worker.env_clear().stdin(file);
        if self.log.to_error {
            worker.arg("-d");
        }
        if self.spool.is_private {
            // Its folder is here already.
            worker.arg("--spool=.");
        } else {
            worker.stdout(Stdio::null());
            if !self.log.to_error {
                worker.stderr(Stdio::null());
            }
            worker.current_dir("/");
            bu_sys::launch::new_session(&mut worker, false);
        }
        worker.arg("--run").arg(job.name());
        Ok(worker)
    }
}

/// The worker: run the job that is the standard input, and send its output.
fn work(name: &OsStr, is_private: bool) -> io::Result<()> {
    let job = Entry::parse(name).ok_or_else(|| bad("this is no job"))?;
    let mut file = bu_sys::stdin_file()?;
    let uid = spool::verify(&file)?;
    // The shell shares the place in the file, which has to stay at its start.
    let mut start = [0; 1024];
    let length = file.read_at(&mut start, 0)?;
    file.rewind()?;
    let head = Head::parse(&start[..length]).filter(|head| head.uid == uid);
    let head = head.ok_or_else(|| bad("its head is damaged"))?;
    let (own, effective) = bu_sys::user_ids();
    let nice = job.nice();
    if nice > 0 {
        use bu_sys::process::{getpriority, setpriority, Scope};
        let before = getpriority(Scope::Process, 0)?;
        setpriority(Scope::Process, 0, (before + nice).min(19))?;
    }
    if is_private {
        if (own, effective) != (uid, uid) {
            return Err(bad("this is somebody else's"));
        }
        shell(file, None)?;
        return Ok(());
    }
    become_owner(uid, head.gid)?;
    let mut output = anonymous()?;
    shell(file, Some(&output))?;
    let length = output.metadata()?.len();
    if head.mail == Mail::Never || length == 0 && head.mail == Mail::Output {
        return Ok(());
    }
    output.rewind()?;
    send(&head.to, job.number, output)
}
/// Take the user ID and the groups of a job's owner, and give up root for good. The groups are
/// those that the account has now. The one that the job was made with is its first if the account
/// still has it.
fn become_owner(uid: u32, gid: u32) -> io::Result<()> {
    use bu_sys::process::{setresgid, setresuid, take_account_groups};
    if bu_sys::user_ids() != (0, 0) {
        return Err(bad("only root can run another account's job"));
    }
    let account = bu_sys::identity::session::account_by_uid(Path::new("/"), uid)
        .ok_or_else(|| bad(format!("user ID {uid} has no account")))?;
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
/// Run the job with nothing from the daemon. Its own text brings the environment, the mask, and
/// the folder.
fn shell(job: File, output: Option<&File>) -> io::Result<()> {
    let mut shell = Command::new("/bin/sh");
    shell.arg0("sh").env_clear().stdin(job);
    if let Some(output) = output {
        shell.current_dir("/").stdout(output.try_clone()?).stderr(output.try_clone()?);
    }
    shell.status().map(drop).map_err(|e| bu_diag::labeled("/bin/sh", e))
}
/// A file without a name for the output.
fn anonymous() -> io::Result<File> {
    let mut bytes = [0u8; 16];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let path = Path::new("/tmp").join(format!(".atd-{:032x}", u128::from_ne_bytes(bytes)));
    let file = File::options().read(true).append(true).create_new(true).mode(0o600).open(&path)?;
    fs::remove_file(path)?;
    Ok(file)
}
/// Send the output as the job's owner. sendmail then writes to nothing that the owner cannot.
fn send(to: &[u8], number: u32, mut output: File) -> io::Result<()> {
    let name = bu_sys::os_str(to);
    if !is_address(name) {
        return Err(bad("no mail can go to such a name"));
    }
    if !Path::new(MAILER).exists() {
        return Err(bad(format!("its output is lost, because there is no {MAILER}")));
    }
    let mut sender = Command::new(MAILER)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .arg("-i")
        .arg(name)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let written = sender.stdin.take().map_or(Ok(()), |mut input| {
        write!(input, "Subject: Output from your job {number:8}\nTo: ")?;
        input.write_all(to)?;
        input.write_all(b"\n\n")?;
        io::copy(&mut output, &mut input).map(drop)
    });
    let status = sender.wait()?;
    written?;
    match status.success() {
        true => Ok(()),
        false => Err(bad("sendmail did not take its output")),
    }
}
