//! The process that reads the configuration, holds the sockets and logs, and keeps the workers.
use crate::{
    conf::*,
    limits::Journal,
    listen::{self, Listener, When},
    log::{cause, failure, report, Clock, MODE},
    owned::{self, Owned},
    quic::{Boxes, Mail},
    read::{self, Fault, Ways},
    serve::as_path,
    signals::{self, Signals},
    spool::beside,
    tally, tls,
    worker::{End, Worker},
};
use bu_sys::{
    events::{Interest, Poller},
    privilege, process,
    shell::{self, Fork, Limit},
};
use std::{
    cell::RefCell,
    fs::{self, File, OpenOptions},
    io::{self, PipeReader, PipeWriter, Read, Write},
    os::{
        fd::AsFd,
        unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    },
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};

/// CAP_NET_RAW, with which a socket can come from any address (ip(7)), as a bit of a set.
const RAW_NETWORK: u64 = 1 << 13;
/// Whether the system has such sets.
const KEEPS_RIGHTS: bool = cfg!(any(target_os = "linux", target_os = "breenix"));
/// The code of a worker that will not get any further when it is started again.
const FATAL: i32 = 2;
/// How long workers have to end at once before they are killed.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long the workers of a reload have until all of them serve.
const BEGINNING: Duration = Duration::from_secs(10);

struct Child {
    pid: i32,
    number: usize,
    /// Whether it has said that it serves.
    is_ready: bool,
    /// Whether it is one of a reload that is not over.
    is_new: bool,
    /// Whether it was told to end, and whether at once.
    is_leaving: bool,
    is_stopped: bool,
    /// When it is killed.
    until: Option<Instant>,
    journal: Journal,
    /// Where it counts for stub_status.
    line: usize,
    boxes: Option<Rc<Boxes>>,
}
impl Child {
    /// Tell it to end. One that does not serve yet may be stuck, and has no clients to lose.
    fn dismiss(&mut self, number: i32) {
        self.is_leaving = true;
        self.is_stopped |= number == signals::STOP;
        if self.is_stopped || !self.is_ready {
            self.until = self.until.or(Some(Instant::now() + PATIENCE));
        }
        let _ = process::kill(self.pid, number);
    }
}

/// A reload whose workers do not all serve yet. Its configuration is that of the master for the
/// time being, and has all that it opened. Until it is over, it changes nothing that the old
/// workers use.
struct Reload {
    old: Rc<Config>,
    boxes: Option<Rc<Boxes>>,
    until: Instant,
    /// The old workers that ended meanwhile, by their numbers.
    lost: Vec<usize>,
}

pub struct Master<'a> {
    ways: &'a Ways,
    config: Rc<Config>,
    clock: Clock,
    /// Whether the server has left its terminal.
    is_daemon: bool,
    children: Vec<Child>,
    /// Those of the present workers, and the number of the next one.
    boxes: Option<Rc<Boxes>>,
    next: u16,
    reload: Option<Reload>,
    /// Whether the logs are to be opened again. That waits for the end of a reload, since only
    /// then it is clear whose they are.
    is_reopening: bool,
    /// Where each worker writes its process number once it serves.
    reports: (PipeReader, PipeWriter),
}

/// Say that the workers of NEW look after each socket for QUIC that those of OLD had, where NEW
/// has the address too.
fn pass_ports(old: &Config, boxes: Option<&Boxes>, new: &Config) {
    let Some(boxes) = boxes else {
        return;
    };
    for (number, listener) in old.listeners.iter().enumerate() {
        if listener.is_quic() && new.listeners.iter().any(|own| own.is_same(listener)) {
            boxes.pass(number);
        }
    }
}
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
/// Find the place of this process's name. Each child of fork() has to, so this cannot come before
/// the keys are read. With keys in its memory, only root can find it. Another user may for
/// this moment, when other processes of that user could look in too: they can read the same files.
/// teapot(8) says so.
fn title(config: &Config) -> bu_sys::Title {
    let is_barred = config.has_keys && bu_sys::user_ids().1 != 0;
    if is_barred {
        let _ = bu_sys::privilege::set_dumpable(true);
    }
    let title = bu_sys::Title::new();
    if is_barred {
        let _ = tls::guard();
    }
    title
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
/// Have what the workers need where clients may change files: one turn for all of them.
pub fn prepare_names(config: &Config) -> Result<(), String> {
    let mut nodes = config.nodes.iter().map(|node| &node.settings);
    let stores = |settings: &Settings| {
        let mut all = Protocol::KEEPING.iter();
        all.any(|protocol| settings.onward(*protocol).has_store())
    };
    if nodes.all(|settings| settings.dav_methods == 0 && !stores(settings)) {
        return Ok(());
    }
    // This process can make files beside that one.
    let path = pid_path(config);
    let made = config.memory.names.prepare(&path);
    made.map_err(|error| failure("open()", &[&beside(&path)[..], b"*"].concat(), &error))
}
/// Write the number of this process to the pid file, which it takes away in the end.
fn write_pid(config: &Config, mut file: &File) -> io::Result<()> {
    file.set_len(0)?;
    writeln!(file, "{}", std::process::id())?;
    let own = Owned::new(as_path(&pid_path(config)))?;
    config.pid.replace(Some(Rc::new(own)));
    Ok(())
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
            owned::disown();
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
    write_pid(&config, &pid)?;
    drop(pid);
    let has_master = config.main.master != Some(false);
    let mut master = Master {
        ways,
        config: Rc::new(config),
        clock,
        is_daemon,
        children: Vec::new(),
        boxes: None,
        next: 0,
        reload: None,
        is_reopening: false,
        reports: io::pipe()?,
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
        let mut worker = Worker::new(Rc::clone(&self.config), 0, 0, None, None)?;
        loop {
            match worker.run(signals)? {
                End::Reload => {
                    let Some(config) = self.read_again() else {
                        continue;
                    };
                    match worker.change(Rc::clone(&config)) {
                        Ok(()) => {
                            let old = self.change(config);
                            self.take_over(&old);
                        }
                        Err(error) => {
                            let text = format!("epoll_ctl() failed ({})", cause(&error));
                            self.say(Level::Alert, &text);
                        }
                    }
                }
                End::Done | End::Stopped => {
                    drop(worker);
                    self.config.memory.names.settle();
                    return Ok(());
                }
            }
        }
    }
    fn end(&mut self) {
        self.config.close();
        self.say(Level::Notice, "exit");
    }

    /// Start the workers, and do what the signals say until the last of them is gone.
    fn manage(&mut self, signals: &mut Signals) -> io::Result<()> {
        let line = std::env::args_os().map(|word| word.to_string_lossy().into_owned());
        let line: Vec<_> = line.collect();
        title(&self.config).set(&format!("teapot: master process {}", line.join(" ")));
        // It waits for signals, the reports of workers, and the end of a time. Nothing else may
        // hold it up.
        bu_sys::nonblocking(self.reports.0.as_fd())?;
        let mut poller = Poller::new()?;
        poller.add(self.reports.0.as_fd(), 0, Interest::Read)?;
        let mut events = Vec::new();
        self.boxes = self.make_boxes(&Rc::clone(&self.config))?;
        self.start_workers(signals);
        // Whether the server ends.
        let mut is_ending = false;
        loop {
            let times = self.children.iter().filter_map(|child| child.until);
            let next = times.chain(self.reload.as_ref().map(|reload| reload.until));
            let next = next.map(|next| next.saturating_duration_since(Instant::now()));
            // This process forgets the keys of old tickets too.
            let keys = self.config.memory.keys.as_ref();
            let limit = next.chain(keys.map(|keys| keys.go_on())).min();
            poller.wait(&mut events, limit, signals.welcome)?;
            self.hear();
            self.look_at_reload(signals);
            for child in &mut self.children {
                if child.until.is_some_and(|until| until <= Instant::now()) {
                    child.until = None;
                    let _ = process::kill(child.pid, 9);
                }
            }
            for (number, what) in [(signals::STOP, "exiting"), (signals::INTERRUPT, "exiting")] {
                if let Some(text) = signals.take(number) {
                    self.say(Level::Notice, &format!("{text}, {what}"));
                    is_ending = true;
                    self.signal(signals::STOP);
                }
            }
            if let Some(text) = signals.take(signals::QUIT) {
                self.say(Level::Notice, &format!("{text}, shutting down"));
                is_ending = true;
                self.signal(signals::QUIT);
                self.config.listeners.iter().for_each(Listener::close);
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
                self.is_reopening = true;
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
            self.look_at_reload(signals);
            if self.reload.is_none() && std::mem::take(&mut self.is_reopening) {
                self.reopen();
            }
            if is_ending && self.children.is_empty() {
                return Ok(());
            }
        }
    }
    /// Send all workers a signal that ends them. A reload has nothing to wait for then.
    fn signal(&mut self, number: i32) {
        self.finish_reload();
        for child in &mut self.children {
            child.dismiss(number);
        }
    }
    /// Take note of the workers that have said that they serve.
    fn hear(&mut self) {
        // Each report has four bytes, and comes as a whole.
        let mut bytes = [0; 256];
        while let Ok(size @ 1..) = self.reports.0.read(&mut bytes) {
            for pid in bytes[..size].chunks_exact(4) {
                for child in &mut self.children {
                    if child.pid.to_ne_bytes() == *pid {
                        child.is_ready = true;
                        // One that ends at once has no clients to wait for.
                        if !child.is_stopped {
                            child.until = None;
                        }
                    }
                }
            }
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

    /// Read the configuration again, and start its workers. Those of before go on until all of
    /// the new ones serve.
    fn replace_workers(&mut self, signals: &mut Signals) {
        self.abandon(
            "another reload came before all new worker processes served",
            signals,
        );
        let Some(config) = self.read_again() else {
            return;
        };
        let boxes = match self.make_boxes(&config) {
            Ok(boxes) => boxes,
            Err(error) => {
                let text = format!("socketpair() failed ({})", cause(&error));
                return self.say(Level::Emerg, &text);
            }
        };
        self.reload = Some(Reload {
            old: self.change(config),
            boxes: std::mem::replace(&mut self.boxes, boxes),
            until: Instant::now() + BEGINNING,
            lost: Vec::new(),
        });
        self.start_workers(signals);
    }
    /// End a reload if all of its workers serve, or if its time is up.
    fn look_at_reload(&mut self, signals: &mut Signals) {
        let Some(reload) = &self.reload else {
            return;
        };
        let mut new = self.children.iter().filter(|child| child.is_new);
        if new.all(|child| child.is_ready) {
            self.finish_reload();
        } else if reload.until <= Instant::now() {
            self.abandon("a new worker process does not begin to serve", signals);
        }
    }
    /// Let the old workers go, and close the sockets that only they had.
    fn finish_reload(&mut self) {
        let Some(reload) = self.reload.take() else {
            return;
        };
        pass_ports(&reload.old, reload.boxes.as_deref(), &self.config);
        self.take_over(&reload.old);
        for child in &mut self.children {
            if !std::mem::take(&mut child.is_new) && !child.is_leaving {
                child.dismiss(signals::QUIT);
            }
        }
    }
    /// Go back to the old workers and their configuration, if a reload is not over. With some of
    /// the new workers alone, clients would wait at the sockets of the others.
    fn abandon(&mut self, why: &str, signals: &mut Signals) {
        let Some(reload) = self.reload.take() else {
            return;
        };
        pass_ports(&self.config, self.boxes.as_deref(), &reload.old);
        self.boxes = reload.boxes;
        for child in &mut self.children {
            if std::mem::take(&mut child.is_new) {
                child.dismiss(signals::QUIT);
            }
        }
        // This undoes the reload, before a worker that starts could get anything of it.
        self.change(reload.old).close();
        self.say(
            Level::Alert,
            &format!("{why}, going on with the old configuration"),
        );
        for number in reload.lost {
            self.start_again(number, signals);
        }
    }
    /// Boxes for the workers of a configuration, if it has any use for them.
    fn make_boxes(&mut self, config: &Config) -> io::Result<Option<Rc<Boxes>>> {
        if !config.listeners.iter().any(Listener::is_quic) {
            return Ok(None);
        }
        let boxes = Boxes::new(self.next, config.main.workers(), config.listeners.len())?;
        self.next = boxes.next();
        Ok(Some(Rc::new(boxes)))
    }
    fn start_workers(&mut self, signals: &mut Signals) {
        self.say(Level::Notice, "start worker processes");
        let mut missing = Vec::new();
        for number in 0..self.config.main.workers() {
            if self.start(number, signals) {
                continue;
            }
            if self.reload.is_some() {
                return self.abandon("a new worker process could not be started", signals);
            }
            missing.push(number);
        }
        missing.into_iter().for_each(|number| self.give_up(number));
    }
    fn start_again(&mut self, number: usize, signals: &mut Signals) {
        if !self.start(number, signals) {
            self.give_up(number);
        }
    }
    /// Go on without a worker. No client may wait at a socket that nobody looks after.
    fn give_up(&self, number: usize) {
        for listener in self.config.listeners.iter() {
            listener.give_up(number, self.config.main.workers());
        }
        let is_closed = self.config.listeners.iter().all(Listener::is_closed);
        if !is_closed && self.children.iter().all(|child| child.is_leaving) {
            self.say(
                Level::Alert,
                "no worker process is left, so all addresses are closed",
            );
            self.config.listeners.iter().for_each(Listener::close);
        }
    }
    /// Start a worker. False means that there can be no more processes.
    fn start(&mut self, number: usize, signals: &mut Signals) -> bool {
        let journal = match Journal::new(&self.config) {
            Ok(journal) => journal,
            Err(error) => {
                let text = format!("mmap() failed ({})", cause(&error));
                self.say(Level::Alert, &text);
                return false;
            }
        };
        let line = tally::free_line(self.children.iter().map(|child| child.line));
        match shell::fork() {
            Ok(Fork::Parent(pid)) => {
                self.say(Level::Notice, &format!("start worker process {pid}"));
                self.children.push(Child {
                    pid,
                    number,
                    is_ready: false,
                    is_new: self.reload.is_some(),
                    is_leaving: false,
                    is_stopped: false,
                    until: None,
                    journal,
                    line,
                    boxes: self.boxes.clone(),
                });
                true
            }
            Ok(Fork::Child) => {
                // Those of the other workers are the master's.
                let mut before: Vec<Rc<Boxes>> = Vec::new();
                for boxes in self.children.drain(..).filter_map(|child| child.boxes) {
                    let own = self.boxes.iter().chain(&before);
                    if !own.into_iter().any(|own| Rc::ptr_eq(own, &boxes)) {
                        before.push(boxes);
                    }
                }
                let mail = self.boxes.take().map(|own| Mail::new(own, number, before));
                journal.begin();
                std::process::exit(self.work(number, line, mail, signals))
            }
            Err(error) => {
                let text = format!(
                    "fork() failed while spawning \"worker process\" ({})",
                    cause(&error)
                );
                self.say(Level::Alert, &text);
                false
            }
        }
    }
    /// The whole life of a worker, and the code that it ends with.
    fn work(
        &mut self,
        number: usize,
        line: usize,
        mail: Option<Mail>,
        signals: &mut Signals,
    ) -> i32 {
        owned::disown();
        let title = title(&self.config);
        title.set("teapot: worker process");
        // A socket stays open for clients as long as any process has it, so this one keeps only
        // those that it looks after. Nothing that can wait comes before that.
        if let Some(reload) = self.reload.take() {
            reload.old.listeners.iter().for_each(Listener::close);
        }
        for listener in self.config.listeners.iter() {
            listener.keep(number, self.config.main.workers());
        }
        if let Err(text) = self.settle(number) {
            self.say(Level::Emerg, &text);
            return FATAL;
        }
        let ended = self
            .config
            .listeners
            .iter()
            .try_for_each(Listener::begin)
            .and_then(|()| Worker::new(Rc::clone(&self.config), number, line, Some(title), mail))
            .and_then(|mut worker| {
                // A master that is gone has no use for it.
                let _ = self.reports.1.write_all(&std::process::id().to_ne_bytes());
                worker.run(signals)
            });
        self.config.memory.names.settle();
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
            // Only one of the rights of the super-user stays, and only where a server is to see
            // addresses that this machine does not have (capabilities(7)).
            let stays = main.is_transparent && KEEPS_RIGHTS && user.uid != 0;
            if stays {
                privilege::keep_capabilities(true)
                    .map_err(|error| failed("prctl(PR_SET_KEEPCAPS)", &error))?;
            }
            process::setresuid(user.uid, user.uid, user.uid)
                .map_err(|error| failed(&format!("setuid({})", user.uid), &error))?;
            if stays {
                let own = privilege::capabilities().and_then(|own| {
                    let permitted = own.permitted & RAW_NETWORK;
                    privilege::set_capabilities(privilege::Capabilities {
                        effective: permitted,
                        permitted,
                        inheritable: 0,
                    })
                });
                own.map_err(|error| failed("capset()", &error))?;
            }
            if self.config.has_keys {
                // Another user can mean another setting (proc(5), suid_dumpable).
                tls::guard().map_err(|error| failed("prctl(PR_SET_DUMPABLE)", &error))?;
            }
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
            child.journal.take_back();
            // More workers than there are lines share the last one.
            if self.children.iter().all(|other| other.line != child.line) {
                self.config.memory.tally.clear(child.line);
            }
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
            if child.is_new {
                self.abandon("a new worker process ended", signals);
                continue;
            }
            if let Some(reload) = &mut self.reload {
                reload.lost.push(child.number);
                continue;
            }
            if status.code() == Some(FATAL) {
                let text = format!(
                    "worker process {pid} exited with fatal code {FATAL} and cannot be respawned"
                );
                self.say(Level::Alert, &text);
                self.give_up(child.number);
                continue;
            }
            self.start_again(child.number, signals);
        }
    }

    /// Read the configuration again, and open what it needs. If it does not hold, everything
    /// stays as it is.
    fn read_again(&self) -> Option<Rc<Config>> {
        self.say(Level::Notice, "reconfiguring");
        let say = |level, text: &str| match text {
            read::HOLDS => (),
            text => self.say(level, text),
        };
        let zone = crate::zone();
        let memory = Some(&*self.config.memory);
        // Whether there is a master was settled when the server started.
        let master = Some(self.config.main.master);
        let mut config = match read::configuration(self.ways, zone, (memory, master), &say) {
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
        let when = match config.main.master {
            Some(false) => When::Now,
            _ => When::Later,
        };
        let workers = config.main.workers();
        if let Err(text) = listen::open(
            &config.listeners,
            &self.config.listeners,
            workers,
            when,
            &say,
        ) {
            say(Level::Emerg, &text);
            return None;
        }
        if let Err(text) = prepare_names(&config) {
            say(Level::Emerg, &text);
            return None;
        }
        let new = pid_path(&config);
        if pid_path(&self.config) == new {
            config.pid = RefCell::clone(&self.config.pid);
        } else {
            let written = open_pid(&config).and_then(|file| {
                write_pid(&config, &file).map_err(|error| failure("write()", &new, &error))
            });
            if let Err(text) = written {
                say(Level::Emerg, &text);
                return None;
            }
        }
        Some(Rc::new(config))
    }
    fn change(&mut self, config: Rc<Config>) -> Rc<Config> {
        self.clock = Clock::new(config.zone.clone());
        let before = std::mem::replace(&mut self.config, config);
        if self.is_daemon {
            take_errors(&self.config);
        }
        before
    }
    /// Go on with the present configuration for good, and give up what only the last one has.
    fn take_over(&self, old: &Config) {
        self.config.listeners.iter().for_each(Listener::take_over);
        old.close();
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
