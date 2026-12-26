//! The process that reads the configuration, holds the sockets and logs, and keeps the workers.
use crate::{
    conf::*,
    listen,
    log::{cause, failure, report, Clock, MODE},
    read::{self, Fault, Ways},
    serve::as_path,
    signals::{self, Signals},
    worker::{End, Worker},
};
use bu_sys::{
    events::Poller,
    process,
    shell::{self, Fork, Limit},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, PipeReader, PipeWriter, Read, Write},
    os::unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};

/// The code of a worker that will not get any further when it is started again.
const FATAL: i32 = 2;
/// How long workers have to end at once before they are killed.
const PATIENCE: Duration = Duration::from_secs(5);

struct Child {
    pid: i32,
    number: usize,
    /// Whether it was told to end.
    is_leaving: bool,
}

pub struct Master<'a> {
    ways: &'a Ways,
    config: Rc<Config>,
    clock: Clock,
    /// Whether the server has left its terminal.
    is_daemon: bool,
    children: Vec<Child>,
}

/// Where new workers say that they serve, until they have done so.
type Ready = Option<(PipeReader, PipeWriter)>;

/// The logs of the top, and the clock to write to them with.
fn tell(config: &Config, clock: &Clock, level: Level, text: &str) {
    let logs = config.main.error_log.as_deref();
    report(
        &config.logs,
        clock,
        logs.map_or(&[][..], |logs| logs),
        level,
        None,
        text,
    );
}
fn take_errors(config: &Config) {
    if let Some((file, _)) = config.main.error_log.as_ref().and_then(|logs| logs.first()) {
        // Without it the messages of a crash are lost, and nothing else.
        let _ = config.logs.take_errors(*file);
    }
}
pub fn pid_path(config: &Config) -> Vec<u8> {
    config.main.pid.clone().unwrap_or_else(|| crate::PID.into())
}
/// Open the pid file, which holds what it did until the server runs.
pub fn open_pid(config: &Config) -> Result<File, String> {
    let path = pid_path(config);
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(MODE)
        .open(as_path(&path))
        .map_err(|error| failure("open()", &path, &error))
}
fn write_pid(mut file: &File) -> io::Result<()> {
    file.set_len(0)?;
    writeln!(file, "{}", std::process::id())
}

/// Run the server with a configuration whose sockets are open.
pub fn run(ways: &Ways, config: Config, pid: File) -> io::Result<ExitCode> {
    let clock = Clock::new(config.zone.clone());
    let say = |level, text: &str| tell(&config, &clock, level, text);
    let method = if config.main.uses_poll == Some(true)
        || !cfg!(any(target_os = "linux", target_os = "breenix"))
    {
        "poll"
    } else {
        "epoll"
    };
    say(
        Level::Notice,
        &format!("using the \"{method}\" event method"),
    );
    say(Level::Notice, crate::SERVER);
    if let Ok([name, _, release, ..]) = bu_sys::system_fields() {
        say(
            Level::Notice,
            &format!("OS: {} {}", name.display(), release.display()),
        );
    }
    if let Ok(limits) = shell::limit(Limit::Files) {
        let [soft, hard] =
            limits.map(|limit| limit.map_or("unlimited".into(), |limit| limit.to_string()));
        say(
            Level::Notice,
            &format!("getrlimit(RLIMIT_NOFILE): {soft}:{hard}"),
        );
    }
    let is_daemon = config.main.daemon != Some(false);
    if is_daemon {
        if let Fork::Parent(_) = shell::fork()? {
            return Ok(ExitCode::SUCCESS);
        }
        process::setsid()?;
        bu_sys::replace_umask(0);
        let null = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/null")?;
        bu_sys::launch::redirect(&null, 0)?;
        bu_sys::launch::redirect(&null, 1)?;
        take_errors(&config);
    }
    let mut signals = Signals::new()?;
    write_pid(&pid)?;
    drop(pid);
    let has_master = config.main.master != Some(false);
    let mut master = Master {
        ways,
        config: Rc::new(config),
        clock,
        is_daemon,
        children: Vec::new(),
    };
    let result = match has_master {
        true => master.manage(&mut signals),
        false => master.serve_alone(&mut signals),
    };
    master.end();
    result.map(|()| ExitCode::SUCCESS)
}

impl Master<'_> {
    fn say(&self, level: Level, text: &str) {
        tell(&self.config, &self.clock, level, text);
    }
    /// Without a master this process does all of it.
    fn serve_alone(&mut self, signals: &mut Signals) -> io::Result<()> {
        let mut worker = Worker::new(Rc::clone(&self.config), 0, None)?;
        loop {
            match worker.run(signals)? {
                End::Reload => {
                    if let Some(old) = self.reload() {
                        self.clear_away(&old);
                        worker.change(Rc::clone(&self.config))?;
                    }
                }
                End::Done | End::Stopped => return Ok(()),
            }
        }
    }
    fn end(&mut self) {
        let _ = fs::remove_file(as_path(&pid_path(&self.config)));
        listen::unlink(&self.config.listeners, &[]);
        self.say(Level::Notice, "exit");
    }

    /// Start the workers, and do what the signals say until the last of them is gone.
    fn manage(&mut self, signals: &mut Signals) -> io::Result<()> {
        let line = std::env::args_os().map(|word| word.to_string_lossy().into_owned());
        let line: Vec<_> = line.collect();
        bu_sys::Title::new().set(&format!("nginx: master process {}", line.join(" ")));
        // It waits for signals alone.
        let mut poller = Poller::new()?;
        let mut events = Vec::new();
        self.start_workers(signals)?;
        // Whether the server ends, and when it stops waiting for that.
        let mut is_ending = false;
        let mut last = None;
        loop {
            let limit = last.map(|last: Instant| last.saturating_duration_since(Instant::now()));
            poller.wait(&mut events, limit, signals.welcome)?;
            if last.is_some_and(|last| last <= Instant::now()) {
                self.signal(9);
                last = None;
            }
            for (number, what) in [(signals::STOP, "exiting"), (signals::INTERRUPT, "exiting")] {
                if let Some(text) = signals.take(number) {
                    self.say(Level::Notice, &format!("{text}, {what}"));
                    is_ending = true;
                    last = last.or(Some(Instant::now() + PATIENCE));
                    self.signal(signals::STOP);
                }
            }
            if let Some(text) = signals.take(signals::QUIT) {
                self.say(Level::Notice, &format!("{text}, shutting down"));
                is_ending = true;
                self.signal(signals::QUIT);
                listen::close(&self.config.listeners);
            }
            if let Some(text) = signals.take(signals::PAUSE) {
                // A terminal sends it whenever its window changes.
                if !self.is_daemon {
                    self.say(Level::Notice, &format!("{text}, ignoring"));
                } else {
                    self.say(
                        Level::Notice,
                        &format!("{text}, stop accepting connections"),
                    );
                    self.signal(signals::QUIT);
                }
            }
            if let Some(text) = signals.take(signals::RELOAD) {
                self.say(Level::Notice, &format!("{text}, reconfiguring"));
                if !is_ending {
                    self.replace_workers(signals);
                }
            }
            if let Some(text) = signals.take(signals::REOPEN) {
                self.say(Level::Notice, &format!("{text}, reopening logs"));
                self.reopen();
            }
            if let Some(text) = signals.take(signals::UPGRADE) {
                self.say(
                    Level::Error,
                    &format!("{text}, ignoring: a program that runs cannot be replaced"),
                );
            }
            if let Some(text) = signals.take(signals::CHILD) {
                self.say(Level::Notice, &text);
            }
            self.reap(signals, is_ending);
            if is_ending && self.children.is_empty() {
                return Ok(());
            }
        }
    }
    /// Send all workers a signal that ends them.
    fn signal(&mut self, number: i32) {
        for child in &mut self.children {
            child.is_leaving = true;
            let _ = process::kill(child.pid, number);
        }
    }
    fn reopen(&mut self) {
        self.say(Level::Notice, "reopening logs");
        let owner = self.config.main.user.as_ref().map(|user| user.uid);
        if let Err(text) = self.config.logs.open(owner) {
            self.say(Level::Emerg, &text);
        }
        if self.is_daemon {
            take_errors(&self.config);
        }
        for child in &self.children {
            let _ = process::kill(child.pid, signals::REOPEN);
        }
    }

    /// Read the configuration again, and let new workers take over from those of before. If none
    /// of the new ones gets as far as to serve, the old ones and their configuration stay.
    fn replace_workers(&mut self, signals: &mut Signals) {
        let Some(old) = self.reload() else {
            return;
        };
        let before = self.children.len();
        let started = self.start_workers(signals);
        if matches!(started, Ok(true)) {
            self.clear_away(&old);
            for child in &mut self.children[..before] {
                child.is_leaving = true;
                let _ = process::kill(child.pid, signals::QUIT);
            }
            return;
        }
        for child in &mut self.children[before..] {
            child.is_leaving = true;
        }
        let new = self.change(old);
        self.clear_away(&new);
        let why = started.map_or_else(|error| format!(" ({})", cause(&error)), |_| String::new());
        self.say(
            Level::Alert,
            &format!("no new worker process serves{why}, going on with the old configuration"),
        );
    }
    /// Start the workers, and wait until each of them serves or has failed. False means that
    /// none serves.
    fn start_workers(&mut self, signals: &mut Signals) -> io::Result<bool> {
        self.say(Level::Notice, "start worker processes");
        // Each worker has an end to write to, and closes it once it has served or failed.
        let mut ready = Some(io::pipe()?);
        for number in 0..self.config.main.workers() {
            self.start(number, signals, &mut ready);
        }
        let mut reports = Vec::new();
        if let Some((mut reader, writer)) = ready {
            drop(writer);
            reader.read_to_end(&mut reports)?;
        }
        Ok(!reports.is_empty())
    }
    fn start(&mut self, number: usize, signals: &mut Signals, ready: &mut Ready) {
        match shell::fork() {
            Ok(Fork::Parent(pid)) => {
                self.say(Level::Notice, &format!("start worker process {pid}"));
                self.children.push(Child {
                    pid,
                    number,
                    is_leaving: false,
                });
            }
            Ok(Fork::Child) => std::process::exit(self.work(number, signals, ready.take())),
            Err(error) => {
                let text = format!(
                    "fork() failed while spawning \"worker process\" ({})",
                    cause(&error)
                );
                self.say(Level::Alert, &text);
            }
        }
    }
    /// The whole life of a worker, and the code that it ends with.
    fn work(&mut self, number: usize, signals: &mut Signals, ready: Ready) -> i32 {
        let title = bu_sys::Title::new();
        title.set("nginx: worker process");
        if let Err(text) = self.settle(number) {
            self.say(Level::Emerg, &text);
            return FATAL;
        }
        let ended =
            Worker::new(Rc::clone(&self.config), number, Some(title)).and_then(|mut worker| {
                if let Some((_reader, mut writer)) = ready {
                    // A master that is gone has no use for it.
                    let _ = writer.write_all(b"\n");
                }
                worker.run(signals)
            });
        if let Err(error) = ended {
            self.say(
                Level::Alert,
                &format!("the worker cannot go on ({})", cause(&error)),
            );
            return FATAL;
        }
        self.say(Level::Notice, "exiting");
        self.config.logs.flush(None);
        self.say(Level::Notice, "exit");
        0
    }
    /// Take on the limits of a worker, and then its user.
    fn settle(&self, number: usize) -> Result<(), String> {
        let main = &self.config.main;
        let failed = |call: &str, error: &io::Error| format!("{call} failed ({})", cause(error));
        for (value, limit, name) in [
            (main.files, Limit::Files, "RLIMIT_NOFILE"),
            (main.core, Limit::Core, "RLIMIT_CORE"),
        ] {
            let result = value.map_or(Ok(()), |value| shell::set_limit(limit, [Some(value); 2]));
            if let Err(error) = result {
                self.say(
                    Level::Alert,
                    &failed(
                        &format!("setrlimit({name}, {})", value.unwrap_or(0)),
                        &error,
                    ),
                );
            }
        }
        if let Some(nice) = main.priority {
            if let Err(error) = process::setpriority(process::Scope::Process, 0, nice) {
                self.say(
                    Level::Alert,
                    &failed(&format!("setpriority({nice})"), &error),
                );
            }
        }
        if let Some(user) = &main.user {
            process::take_account_groups(&user.name, user.gid, &user.groups).map_err(|error| {
                failed(
                    &format!("initgroups({}, {})", user.name.escape_ascii(), user.gid),
                    &error,
                )
            })?;
            process::setresgid(user.gid, user.gid, user.gid)
                .map_err(|error| failed(&format!("setgid({})", user.gid), &error))?;
            process::setresuid(user.uid, user.uid, user.uid)
                .map_err(|error| failed(&format!("setuid({})", user.uid), &error))?;
        }
        if let Some(masks) = &main.processors {
            // The last mask is for all the workers that have none of their own.
            if let Some(mask) = masks.get(number).or(masks.last()) {
                let mut bytes = vec![0; mask.len().div_ceil(64) * 8];
                for (bit, _) in mask.iter().enumerate().filter(|(_, is_used)| **is_used) {
                    bytes[bit / 8] |= 1 << (bit % 8);
                }
                if let Err(error) = bu_sys::klog::sched_setaffinity(0, &bytes) {
                    self.say(Level::Alert, &failed("sched_setaffinity()", &error));
                }
            }
        }
        if let Some(path) = &main.directory {
            let changed = std::env::set_current_dir(as_path(path));
            changed.map_err(|error| {
                failed(&format!("chdir(\"{}\")", as_path(path).display()), &error)
            })?;
        }
        Ok(())
    }
    /// Take note of the workers that ended, and replace those that nobody told to.
    fn reap(&mut self, signals: &mut Signals, is_ending: bool) {
        while let Ok(Some((pid, status))) = shell::wait(-1, false, false) {
            let Some(place) = self.children.iter().position(|child| child.pid == pid) else {
                continue;
            };
            let child = self.children.remove(place);
            let (level, how) = match (status.signal(), status.code()) {
                (Some(signal), _) => (Level::Alert, format!("exited on signal {signal}")),
                (_, code) => (
                    Level::Notice,
                    format!("exited with code {}", code.unwrap_or(0)),
                ),
            };
            self.say(level, &format!("worker process {pid} {how}"));
            if child.is_leaving || is_ending {
                continue;
            }
            if status.code() == Some(FATAL) {
                let text = format!(
                    "worker process {pid} exited with fatal code {FATAL} and cannot be respawned"
                );
                self.say(Level::Alert, &text);
                continue;
            }
            self.start(child.number, signals, &mut None);
        }
    }

    /// Read the configuration again, and go on with it. The one of before comes back, whose
    /// files `clear_away` removes. If the new one does not hold, everything stays as it is.
    fn reload(&mut self) -> Option<Rc<Config>> {
        self.say(Level::Notice, "reconfiguring");
        let say = |level, text: &str| match text {
            read::HOLDS => (),
            text => self.say(level, text),
        };
        let zone = crate::zone();
        let mut config = match read::configuration(self.ways, zone, &say) {
            Ok((config, _)) => config,
            Err(Fault::Here(text)) => {
                say(Level::Emerg, &text);
                return None;
            }
            Err(Fault::Placed(level, text)) => {
                say(level, &text);
                return None;
            }
        };
        // Whether there is a master was settled when the server started.
        config.main.master = self.config.main.master;
        if let Err(text) = listen::open(
            &config.listeners,
            &self.config.listeners,
            config.main.workers(),
            false,
            &say,
        ) {
            say(Level::Emerg, &text);
            listen::unlink(&config.listeners, &self.config.listeners);
            return None;
        }
        let new = pid_path(&config);
        if pid_path(&self.config) != new {
            let written = open_pid(&config).and_then(|file| {
                write_pid(&file).map_err(|error| failure("write()", &new, &error))
            });
            if let Err(text) = written {
                say(Level::Emerg, &text);
                listen::unlink(&config.listeners, &self.config.listeners);
                return None;
            }
        }
        Some(self.change(Rc::new(config)))
    }
    fn change(&mut self, config: Rc<Config>) -> Rc<Config> {
        self.clock = Clock::new(config.zone.clone());
        let before = std::mem::replace(&mut self.config, config);
        if self.is_daemon {
            take_errors(&self.config);
        }
        before
    }
    /// Remove the pid file and the names of sockets that only another configuration has.
    fn clear_away(&self, other: &Config) {
        let path = pid_path(other);
        if path != pid_path(&self.config) {
            let _ = fs::remove_file(as_path(&path));
        }
        listen::unlink(&other.listeners, &self.config.listeners);
    }
}

/// Send the signal of -s to the process that the pid file names.
pub fn send(config: &Config, number: i32) -> Result<(), (Level, String)> {
    let path = pid_path(config);
    let failed = |error: io::Error| (Level::Error, failure("open()", &path, &error));
    let text = fs::read(as_path(&path)).map_err(failed)?;
    let text = String::from_utf8_lossy(&text);
    let text = text.trim_end_matches(['\r', '\n']);
    // Zero and numbers below it would reach other processes than the server.
    let pid = text
        .parse::<i32>()
        .ok()
        .filter(|pid| *pid > 0 && !text.starts_with('+'));
    let shown = as_path(&path).display();
    let pid = pid.ok_or_else(|| {
        (
            Level::Error,
            format!("invalid PID number \"{text}\" in \"{shown}\""),
        )
    })?;
    process::kill(pid, number).map_err(|error| {
        (
            Level::Alert,
            format!("kill({pid}, {number}) failed ({})", cause(&error)),
        )
    })
}
