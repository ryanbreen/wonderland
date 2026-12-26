//! watchdog(8): checks on the health of the system, and a device that restarts the machine when
//! nothing feeds it any more. The settings are those of watchdog.conf(5).
#![forbid(unsafe_code)]
use bu_opt::{
    Arg::{Flag, Required},
    Spec,
};
use bu_proc::Proc;
use bu_sys::{launch, shell::Fork, signal::*};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, TryLockError},
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

mod checks;
mod config;
mod device;
// Only on Linux does the daemon end the machine by itself, but the tests of that run anywhere.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod end;
mod log;
mod programs;
#[cfg(test)]
mod tests;

use checks::{Ping, Sensor, Target, Test, Watched, PAGE};
use config::Config;
use device::{Device, Heartbeat};
use log::{cause, meaning, say, Log, DEBUG, ERR, INFO, NOTICE, WARNING};
use programs::{Group, Outputs};

/// The version of Debian's watchdog whose log lines these are. The first and the last of them
/// name it, and what reads such a log may look for it.
const LIKE: &str = "5.16";

const HELP: &str = "\
Usage: watchdog [OPTION]...
Check the health of the system, and feed the watchdog device while all is well.

  -c, --config-file FILE  read the settings from FILE, not from /etc/watchdog.conf
  -F, --foreground        stay in the foreground, and log to stderr too
  -q, --no-action         check and repair, but never restart, and leave the device alone
  -v, --verbose           log what each check finds
  -s, --sync              write out what the file systems hold at each round
  -b, --softboot          act on the first failure, without a retry
  -f, --force             take an interval or a load that would be refused, and run beside
                          another watchdog
  -X, --loop-exit COUNT   end after COUNT rounds
      --help              show this text
      --version           show the version";
const DEFAULT_CONFIG: &str = "/etc/watchdog.conf";
const PID_FILE: &str = "/var/run/watchdog.pid";
/// Only root can open this one, so nobody else can take the lock on it.
const LOCK_FILE: &str = "/var/run/watchdog.lock";
const OPTIONS: &[Spec] = &[
    Spec::new("config-file", Some('c'), Required),
    Spec::new("force", Some('f'), Flag),
    Spec::new("foreground", Some('F'), Flag),
    Spec::new("loop-exit", Some('X'), Required),
    Spec::new("no-action", Some('q'), Flag),
    Spec::new("softboot", Some('b'), Flag),
    Spec::new("sync", Some('s'), Flag),
    Spec::new("verbose", Some('v'), Flag),
    // Kept only to be refused, as the reference refuses it; -T is no option at all.
    Spec::short_value("interval", 't'),
    Spec::new("help", None, Flag),
    Spec::new("version", None, Flag),
];

// The results of checks that watchdog(8) numbers from the top of a byte, and ENETUNREACH.
const LATE: i32 = 247;
const KILLED: i32 = 248;
const UNCHANGED: i32 = 250;
const NO_LOAD: i32 = 251;
const HOT: i32 = 252;
const LOAD: i32 = 253;
const RESET: i32 = 254;
const FORK: i32 = 255;
const UNREACHABLE: i32 = if cfg!(any(target_os = "linux", target_os = "breenix")) { 101 } else { 51 };

fn path(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}

#[derive(Default)]
struct Options {
    foreground: bool,
    force: bool,
    no_action: bool,
    sync: bool,
    /// The rounds to run, or zero for no end.
    rounds: i64,
}

/// The machine has to stop, because of this error.
#[derive(Debug, PartialEq)]
struct Down(i32);

struct Daemon {
    options: Options,
    config: Config,
    log: Log,
    proc: Arc<Proc>,
    /// The signals that stop the daemon. They stay blocked, and it asks for them.
    mask: u64,
    /// The signals that were blocked before, and the score adjustment for the end of a process
    /// that memory is needed from. The programs get these.
    blocked: u64,
    score: Option<i32>,
    stopped: bool,
    /// The machine is stopping, and nothing changes that.
    ending: bool,
    round: i64,
    device: Option<Device>,
    heartbeat: Option<Heartbeat>,
    fed: Instant,
    outputs: Option<Outputs>,
    /// The locked file, while the PID file is this daemon's.
    lock: Option<File>,
    load: Target,
    no_load: bool,
    no_memory: bool,
    sensors: Vec<Sensor>,
    files: Vec<Watched>,
    pidfiles: Vec<Target>,
    interfaces: Vec<(Target, u64)>,
    socket: Option<UdpSocket>,
    pings: Vec<Ping>,
    tests: Vec<Test>,
    /// What the tests that have ended left running.
    left: Vec<Group>,
}

impl Daemon {
    fn new(options: Options, config: Config, log: Log, proc: Proc) -> Self {
        Self {
            mask: sigmask(SIGTERM) | sigmask(SIGINT) | sigmask(SIGHUP),
            blocked: 0,
            score: None,
            stopped: false,
            ending: false,
            round: 0,
            device: None,
            heartbeat: None,
            fed: Instant::now(),
            outputs: None,
            lock: None,
            load: Target {
                name: b"<load-average>".to_vec(),
                ..Target::default()
            },
            no_load: false,
            no_memory: false,
            sensors: config.sensors.iter().map(|name| Sensor::new(name)).collect(),
            files: config.files.iter().map(|(name, change)| Watched::new(name, *change)).collect(),
            pidfiles: Target::list(&config.pidfiles),
            interfaces: Target::list(&config.interfaces).into_iter().map(|t| (t, 0)).collect(),
            socket: None,
            pings: Vec::new(),
            tests: config.tests.iter().map(|name| Test::new(name, false)).collect(),
            left: Vec::new(),
            options,
            config,
            log,
            proc: Arc::new(proc),
        }
    }
    fn verbose(&self) -> bool {
        self.config.verbose != 0
    }

    /// Stop the machine because of an error, unless it must not be.
    fn down(&mut self, code: i32) -> Result<(), Down> {
        // Whoever stops the daemon wants no restart, also when the signal came just now.
        if self.stops(Duration::ZERO) {
            return Ok(());
        }
        if !self.options.no_action {
            return Err(Down(code));
        }
        if self.verbose() {
            let text = format!("Shutdown blocked by --no-action (error {code} = '{}')", meaning(code));
            say!(self.log, DEBUG, text);
        }
        Ok(())
    }

    /// Feed the device if that is due: once in a second, however long a check takes.
    fn feed(&mut self) -> Result<(), Down> {
        if self.fed.elapsed() < Duration::from_millis(990) {
            return Ok(());
        }
        self.fed = Instant::now();
        let Some(device) = &mut self.device else {
            return Ok(());
        };
        let (action, result) = device.feed();
        if let Some(heartbeat) = &mut self.heartbeat {
            let _ = heartbeat.beat(bu_utmp::now());
        }
        let Err(e) = result else {
            return Ok(());
        };
        say!(self.log, ERR, action, " gave error ", programs::number_and_text(&e), "!");
        if self.config.ignore_errors || self.ending {
            return Ok(());
        }
        self.down(e.raw_os_error().unwrap_or(FORK))
    }

    /// Whether the daemon has to stop, by a signal that came before or that comes in this time.
    fn stops(&mut self, wait: Duration) -> bool {
        // A stopped and continued wait is over early.
        let signal = launch::wait_signal(self.mask, Some(wait));
        self.stopped |= !self.ending && matches!(signal, Ok(Some(_)));
        self.stopped
    }

    /// Let time pass, up to a signal to stop, while the device is fed.
    fn nap(&mut self, time: Duration) -> Result<(), Down> {
        let end = Instant::now() + time;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let due = Duration::from_secs(1).saturating_sub(self.fed.elapsed());
            // A test that takes too long is killed on time.
            let due = due.min(self.watch_tests().unwrap_or(due)).max(Duration::from_millis(1));
            self.stops(left.min(due));
            self.feed()?;
            if self.stopped || Instant::now() >= end {
                return Ok(());
            }
        }
    }

    /// The settings that are not refused.
    fn refusal(&self) -> Option<(u8, String)> {
        const FORCE: &str = "To force parameter(s) use the --force command line option.";
        let Config { interval, timeout, .. } = self.config;
        if interval <= 0 {
            return Some((2, format!("Parameters interval = {interval} in file ")));
        }
        if self.options.force {
            return None;
        }
        if interval >= timeout {
            return Some((
                1,
                format!(
                    "This interval length ({interval}) might reboot the system while the process sleeps! Try {} or less\n{FORCE}",
                    timeout.saturating_sub(1)
                ),
            ));
        }
        let load = self.config.load[0];
        (load > 0 && load < 2).then(|| {
            let text = format!("Using this maximal load average ({load}) might reboot the system too often!\n{FORCE}");
            (1, text)
        })
    }

    /// Find the targets of the pings, and open the socket for them.
    fn find_targets(&mut self) -> Result<(), ExitCode> {
        for name in std::mem::take(&mut self.config.pings) {
            // Only an address: a name would need the network that this is to check.
            let numeric = name[0].is_ascii_digit() && name.iter().all(|b| b.is_ascii_hexdigit() || b"xX.".contains(b));
            let found = std::str::from_utf8(&name).ok().filter(|_| numeric).and_then(|name| {
                let mut found = (name, 0).to_socket_addrs().ok()?;
                found.find_map(|address| match address.ip() {
                    IpAddr::V4(address) => Some(address),
                    IpAddr::V6(_) => None,
                })
            });
            let Some(address) = found else {
                say!(self.log, ERR, "unknown host ", name);
                return Err(ExitCode::FAILURE);
            };
            let address: Ipv4Addr = address;
            let target = Target { name, ..Target::default() };
            self.pings.push(Ping { target, address });
        }
        if !self.pings.is_empty() {
            let socket = bu_sys::icmp::timestamp_socket(&[]).and_then(|socket| {
                socket.set_broadcast(true)?;
                Ok(socket)
            });
            match socket {
                Ok(socket) => self.socket = Some(socket),
                Err(e) => {
                    say!(self.log, ERR, "error opening socket (", bu_sys::errno::reason(&e), ")");
                    return Err(ExitCode::FAILURE);
                }
            }
        }
        Ok(())
    }

    /// Become a daemon. The parent leaves with the answer `true`.
    fn detach(&mut self) -> io::Result<bool> {
        for first in [true, false] {
            if let Fork::Parent(_) = bu_sys::shell::fork()? {
                if first {
                    return Ok(true);
                }
                // Only its child goes on, which can no longer get a terminal.
                std::process::exit(0);
            }
            if first {
                bu_sys::process::setsid()?;
            }
        }
        std::env::set_current_dir("/")?;
        let null = File::options().read(true).write(true).open("/dev/null")?;
        for fd in 0..3 {
            launch::redirect(&null, fd)?;
        }
        self.log.screen = false;
        let directory = self.config.log_directory.as_deref().unwrap_or(b"/dev/null");
        self.outputs = Some(Outputs(path(directory).to_owned()));
        Ok(false)
    }

    /// Take the pid file, unless another watchdog has it.
    fn take_pid_file(&mut self) -> bool {
        // Of two that start at once, only one gets the lock. It ends with the process.
        let lock = File::options().append(true).create(true).mode(0o600).open(LOCK_FILE).and_then(|file| {
            match file.try_lock() {
                Ok(()) => Ok(Some(file)),
                Err(TryLockError::WouldBlock) => Ok(None),
                Err(TryLockError::Error(e)) => Err(e),
            }
        });
        let text = std::fs::read_to_string(PID_FILE).unwrap_or_default();
        let other = text.trim().parse::<i32>().ok().filter(|&pid| pid > 0 && pid != std::process::id() as i32);
        // Debian's watchdog takes no such lock, and shows by its name. A process with another
        // name only got the number of a watchdog that is gone.
        let runs = |pid: &i32| {
            let stat = self.proc.stat(*pid as u32);
            !bu_sys::process_gone(*pid) && stat.map_or(true, |stat| stat.comm == b"watchdog")
        };
        let result = match lock {
            Ok(None) => {
                let user = other.map_or("another watchdog".into(), |pid| format!("PID={pid}"));
                say!(self.log, ERR, "PID file ", PID_FILE, " already used by ", user);
                Ok(())
            }
            Ok(Some(lock)) => match other.filter(runs) {
                Some(pid) => {
                    say!(self.log, ERR, "PID file ", PID_FILE, format!(" already used by PID={pid}"));
                    Ok(())
                }
                None => std::fs::write(PID_FILE, format!("{}\n", std::process::id()))
                    .map(|()| self.lock = Some(lock))
                    .map_err(|e| (PID_FILE, e)),
            },
            Err(e) => Err((LOCK_FILE, e)),
        };
        if let Err((name, e)) = result {
            say!(self.log, ERR, "cannot open PID file ", name, " (", bu_sys::errno::reason(&e), ")");
        }
        if self.lock.is_none() {
            say!(self.log, ERR, "unable to gain lock via PID file");
        }
        self.lock.is_some()
    }
    /// Give up the PID file, and then the lock on it.
    fn remove_pid_file(&mut self) {
        if let Some(_lock) = self.lock.take() {
            let _ = std::fs::remove_file(PID_FILE);
        }
    }

    /// Log the settings.
    fn introduce(&self) {
        let c = &self.config;
        let info = |parts: &[&[u8]]| self.log.line(INFO, parts);
        let yes = |on: bool| if on { "yes" } else { "no" };
        say!(self.log, NOTICE, format!("starting daemon ({LIKE}):"));
        let [one, five, fifteen] = c.load;
        info(&[format!(
            " int={}s realtime={} sync={} load={one},{five},{fifteen} soft={}",
            c.interval,
            yes(c.realtime),
            yes(self.options.sync),
            yes(c.softboot)
        )
        .as_bytes()]);
        if [c.min_memory, c.allocatable, c.max_swap] == [0; 3] {
            info(&[b" memory not checked"]);
        } else {
            info(&[format!(
                " memory: minimum pages = {} free, {} allocatable, max swap {} ({PAGE} byte pages)",
                c.min_memory, c.allocatable, c.max_swap
            )
            .as_bytes()]);
        }
        let each = |none: &str, title: &str, names: &mut dyn Iterator<Item = &Vec<u8>>| {
            let mut names = names.peekable();
            if names.peek().is_none() {
                info(&[none.as_bytes()]);
            }
            names.for_each(|name| info(&[title.as_bytes(), name]));
        };
        each(" ping: no machine to check", "ping: ", &mut self.pings.iter().map(|p| &p.target.name));
        if c.files.is_empty() {
            info(&[b" file: no file to check"]);
        }
        for (name, change) in &c.files {
            info(&[b" file: ", name, format!(":{change}").as_bytes()]);
        }
        each(" pidfile: no server process to check", " pidfile: ", &mut c.pidfiles.iter());
        each(" interface: no interface to check", " interface: ", &mut c.interfaces.iter());
        if !c.sensors.is_empty() {
            info(&[format!(" temperature: maximum = {}", c.max_temperature).as_bytes()]);
        }
        each(" temperature: no sensors to check", " temperature: ", &mut c.sensors.iter());
        if self.tests.is_empty() {
            info(&[b" no test binary files"]);
        } else {
            info(&[format!(" test binary time-out = {}", c.test_timeout).as_bytes()]);
        }
        for test in &self.tests {
            let kind: &[u8] = if test.repairs { b" test/repair V1: " } else { b" test binary V0: " };
            info(&[kind, &test.target.name]);
        }
        match &c.repair {
            None => info(&[b" no repair binary files"]),
            Some(program) => {
                info(&[format!(" repair binary: time-out = {}", c.repair_timeout).as_bytes()]);
                info(&[b" repair binary: program = ", program]);
            }
        }
        info(&[format!(" error retry time-out = {} seconds", c.retry_timeout).as_bytes()]);
        let attempts = match c.repair_maximum {
            1.. => c.repair_maximum.to_string(),
            _ => "unlimited".into(),
        };
        info(&[b" repair attempts = ", attempts.as_bytes()]);
        let or_none = |name: &Option<Vec<u8>>| name.clone().unwrap_or(b"[none]".to_vec());
        info(&[
            b" alive=",
            &or_none(&c.device),
            b" heartbeat=",
            &or_none(&c.heartbeat),
            b" to=",
            &or_none(&c.admin),
            b" no_act=",
            yes(self.options.no_action).as_bytes(),
            b" force=",
            yes(self.options.force).as_bytes(),
        ]);
    }

    /// Open what the rounds need, and take the place of a process that must always run.
    fn prepare(&mut self) {
        if !self.options.no_action {
            if let Some(name) = self.config.device.clone() {
                self.device = Device::open(&name, &self.config, &self.log);
                self.fed = Instant::now();
            }
        }
        if let Some(name) = &self.config.heartbeat {
            match Heartbeat::open(name, self.config.stamps) {
                Ok(heartbeat) => self.heartbeat = Some(heartbeat),
                Err(e) => say!(self.log, ERR, "cannot open ", name, " (", cause(&e), ")"),
            }
        }
        self.find_sensors();
        if self.config.realtime {
            /// SCHED_RR of sched(7).
            const ROUND_ROBIN: u32 = 2;
            /// The programs that it starts are ordinary ones.
            const RESET_ON_FORK: u32 = if cfg!(target_os = "freebsd") { 0 } else { 0x4000_0000 };
            if let Err(e) = bu_sys::lock_memory() {
                say!(self.log, ERR, "cannot lock realtime memory (", cause(&e), ")");
            }
            if let Err(e) = bu_sys::klog::sched_setscheduler(0, ROUND_ROBIN | RESET_ON_FORK, self.config.priority) {
                say!(self.log, ERR, "cannot set scheduler (", cause(&e), ")");
            }
        }
        // Where there is no such killer, or no leave to be spared by it, nothing is lost.
        let own = std::process::id() as i32;
        let score = bu_sys::procctl::oom_score_adj(own).ok().and_then(|score| score.try_into().ok());
        if bu_sys::procctl::set_oom_score_adj(own, -1000).is_ok() {
            self.score = score;
        }
    }

    /// Run the rounds until a signal, or until their number is reached.
    fn run(&mut self) -> Result<(), Down> {
        /// The time that a quick test gets to end in its own round.
        const FOR_TESTS: Duration = Duration::from_millis(50);
        let interval = Duration::from_secs(self.config.interval as u64);
        while !self.stopped {
            self.round += 1;
            self.check_all()?;
            self.nap(FOR_TESTS)?;
            self.poll_tests();
            if self.stopped {
                break;
            }
            self.show_round();
            self.nap(interval - FOR_TESTS)?;
            if self.round == self.options.rounds {
                say!(self.log, WARNING, "loop exit on interval counter reached");
                break;
            }
        }
        Ok(())
    }

    /// Everything after the settings are read.
    fn serve(mut self, config_name: &[u8]) -> ExitCode {
        if let Some((status, text)) = self.refusal() {
            if status == 2 {
                say!(self.log, ERR, text, "\"", config_name, "\" must be > 0");
            } else {
                text.lines().for_each(|line| say!(self.log, ERR, line));
            }
            return ExitCode::from(status);
        }
        if self.config.softboot {
            self.config.retry_timeout = 0;
        }
        let elsewhere = cfg!(not(any(target_os = "linux", target_os = "breenix")));
        if elsewhere && !self.options.no_action {
            let text = "this system has no watchdog device, and cannot be restarted from here: use --no-action";
            say!(self.log, ERR, text);
            return ExitCode::FAILURE;
        }
        if let Some(directory) = &self.config.log_directory {
            use std::os::unix::fs::DirBuilderExt;
            match std::fs::DirBuilder::new().mode(0o750).create(path(directory)) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                    let reason = bu_sys::errno::reason(&e);
                    say!(self.log, ERR, "Cannot create directory ", directory, " (", reason, ")");
                    return ExitCode::from(2);
                }
                _ => (),
            }
        }
        if let Some(directory) = self.config.test_directory.clone() {
            let found = programs::directory(&self, &directory);
            self.tests.extend(found.iter().map(|program| Test::new(program, true)));
        }
        if let Err(status) = self.find_targets() {
            return status;
        }
        // A service outlives whoever reads its messages, and it takes its signals one by one.
        let ready =
            bu_sys::ignore_sigpipe().and_then(|()| sigprocmask(SIG_BLOCK, Some(&self.mask), Some(&mut self.blocked)));
        if let Err(e) = ready {
            return bu_sys::finish("watchdog", Err(e));
        }
        self.blocked &= !self.mask;
        if !self.options.foreground {
            match self.detach() {
                Ok(false) => (),
                Ok(true) => return ExitCode::SUCCESS,
                Err(e) => {
                    say!(self.log, ERR, "cannot become a daemon (", cause(&e), ")");
                    return ExitCode::FAILURE;
                }
            }
        }
        if !self.options.force && !self.take_pid_file() {
            return ExitCode::FAILURE;
        }
        self.introduce();
        self.prepare();
        let result = self.run();
        if let Err(Down(code)) = result {
            #[cfg(target_os = "linux")]
            self.shut_down(code, &mut end::Real);
            #[cfg(target_os = "breenix")]
            self.ask_init(code);
            let _ = code;
            self.end_tests();
            self.remove_pid_file();
            return ExitCode::FAILURE;
        }
        say!(self.log, NOTICE, format!("stopping daemon ({LIKE})"));
        self.end_tests();
        if let Some(Err(e)) = self.device.take().map(Device::close) {
            say!(self.log, ERR, "cannot stop the watchdog device (", cause(&e), ")");
        }
        self.remove_pid_file();
        ExitCode::SUCCESS
    }
}

/// The number that a word starts with, or zero.
fn count(word: &[u8]) -> i64 {
    let word = word.trim_ascii_start();
    let (sign, digits) = match word {
        [b'-', rest @ ..] => (-1, rest),
        _ => (1, word),
    };
    let end = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    let digits = std::str::from_utf8(&digits[..end]).unwrap_or_default();
    match digits {
        "" => 0,
        _ => sign * digits.parse::<i64>().unwrap_or(i64::MAX),
    }
}

/// Read the whole of the settings. A file that has no end is no list of settings.
fn settings(name: &OsStr) -> io::Result<Vec<u8>> {
    const MOST: u64 = 1 << 20;
    let mut text = Vec::new();
    File::open(name)?.take(MOST + 1).read_to_end(&mut text)?;
    if text.len() as u64 > MOST {
        return Err(io::Error::other("it is longer than 1 MiB"));
    }
    Ok(text)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    // The reference reads its options in order: -t is refused where it
    // appears, naming the configuration file chosen so far, and any getopt
    // error before it wins. Both refusals are followed by the usage.
    let (parsed, result) = bu_opt::getopt_partial(OPTIONS, &args);
    if parsed.options.iter().any(|o| o.name == "help") {
        return bu_sys::finish("watchdog", writeln!(bu_sys::stdout(), "{HELP}"));
    }
    if parsed.options.iter().any(|o| o.name == "version") {
        return bu_sys::finish(
            "watchdog",
            bu_diag::print_version("watchdog", env!("CARGO_PKG_VERSION")),
        );
    }
    let log = Log::new();
    let mut options = Options::default();
    let mut config = Config::default();
    let mut name = OsStr::new(DEFAULT_CONFIG);
    let mut refusal = None;
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "config-file" => name = value,
            "force" => options.force = true,
            "foreground" => options.foreground = true,
            "no-action" => options.no_action = true,
            "softboot" => config.softboot = true,
            "sync" => options.sync = true,
            "verbose" => config.verbose += 1,
            "loop-exit" => {
                options.rounds = count(value.as_bytes());
                let text = format!(
                    "NOTE: Using --loop-exit so daemon will exit after {} time intervals",
                    options.rounds
                );
                say!(log, WARNING, text);
            }
            _ => {
                refusal = Some([b"Option -t is no longer valid, please specify it in ", name.as_bytes(), b"."].concat());
                break;
            }
        }
    }
    if let Some(text) = refusal.or(result.err().map(|e| [b"watchdog: ".as_slice(), e.as_bytes()].concat())) {
        let _ = io::stderr().write_all(&[text.as_slice(), b"\n", HELP.as_bytes(), b"\n"].concat());
        return ExitCode::FAILURE;
    }
    match settings(name) {
        Ok(text) => config.read(&text, &log),
        Err(e) => {
            let reason = bu_sys::errno::reason(&e);
            let text = [b"Can't open config file \"", name.as_bytes(), b"\" (", reason.as_bytes(), b")"].concat();
            say!(log, ERR, text);
            return ExitCode::from(2);
        }
    }
    Daemon::new(options, config, log, Proc::new("/")).serve(name.as_bytes())
}
