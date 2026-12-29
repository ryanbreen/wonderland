//! SysV shutdown(8). A countdown owns the cancellation socket, in a process of its own.
#![forbid(unsafe_code)]
use bu_initctl::Stop;
use bu_sys::signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::DirBuilderExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    time::{Duration, Instant, SystemTime},
};
#[cfg(test)]
mod tests;

const HELP: &str = "\
Usage: shutdown [-akfFqQ] [-t SECONDS] [-r | -h [-H | -P]] TIME [MESSAGE...]
       shutdown -c [MESSAGE...]
Use now, minutes, +minutes, +hours:mm, or local hh:mm. Default to maintenance.
-r restarts, -h halts, -H keeps power on, and -P turns it off.
-k only broadcasts warnings. -c cancels a countdown.
-q reduces notices, and -Q leaves at most the first and the last.
-a goes ahead only while root or a user in /etc/shutdown.allow is at a console.
-f skips the file system checks of the next start, and -F asks for them.
-t names the seconds that processes have to end before init kills them.";
/// Where a countdown keeps its lock and the socket that cancels it. Its parent
/// exists on every system this runs on.
#[cfg(target_os = "breenix")]
const DIR: &str = "/run/breenix/shutdown";
#[cfg(target_os = "linux")]
const DIR: &str = "/run/shutdown";
#[cfg(not(any(target_os = "breenix", target_os = "linux")))]
const DIR: &str = "/var/run/shutdown";
/// Where the login programs of the system look.
const NOLOGIN: &str = if cfg!(any(target_os = "breenix", target_os = "linux")) {
    "/run/nologin"
} else {
    "/var/run/nologin"
};
/// Only the init of Linux, and the scripts it runs, know what -t, -f, and -F ask for.
const LINUX: bool = cfg!(target_os = "linux");
/// A refusal that the reference follows with its usage; ours follows it with
/// the help text.
#[derive(Debug)]
struct Usage(String);
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Usage {}
fn usage(message: impl Into<String>) -> io::Error {
    io::Error::other(Usage(message.into()))
}
fn number(s: &[u8]) -> Option<u32> {
    if s.is_empty() || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}
fn minutes(time: &[u8], now: u32) -> Option<u32> {
    if time == b"now" {
        return Some(0);
    }
    let relative = time.starts_with(b"+");
    let rest = time.strip_prefix(b"+").unwrap_or(time);
    let Some(i) = rest.iter().position(|&b| b == b':') else {
        return number(rest);
    };
    let h = number(&rest[..i])?;
    let m = number(&rest[i + 1..])?;
    if m >= 60 || (!relative && h >= 24) {
        return None;
    }
    let when = h.checked_mul(60)?.checked_add(m)?;
    Some(if relative {
        when
    } else {
        (1440 + when - now) % 1440
    })
}
#[derive(Default)]
struct Options {
    action: Option<u8>,
    power: Option<u8>,
    warn: bool,
    cancel: bool,
    allowed: bool,
    skip_check: bool,
    force_check: bool,
    seconds: Option<i32>,
    quiet: u8,
    delay: u32,
    message: Vec<u8>,
    /// Who sends the notices, and from which terminal, if this process does not know.
    sender: Option<(Vec<u8>, Vec<u8>)>,
}
impl Options {
    /// Options may stand anywhere, so that `shutdown now -k` only warns.
    fn parse(mut args: impl Iterator<Item = OsString>) -> io::Result<Self> {
        let mut opts = Self::default();
        let mut words = Vec::new();
        let mut ended = false;
        while let Some(arg) = args.next() {
            let flags = match arg.as_bytes().strip_prefix(b"-") {
                Some(flags) if !ended && !flags.is_empty() => flags,
                _ => {
                    words.push(arg);
                    continue;
                }
            };
            if flags == b"-" {
                ended = true;
                continue;
            }
            for (i, &f) in flags.iter().enumerate() {
                match f {
                    b'h' | b'r' => opts.action = Some(f),
                    b'P' | b'H' => opts.power = Some(f),
                    b'k' => opts.warn = true,
                    b'c' => opts.cancel = true,
                    b'q' | b'Q' => opts.quiet = f,
                    b'a' => opts.allowed = true,
                    b'f' if LINUX => opts.skip_check = true,
                    b'F' if LINUX => opts.force_check = true,
                    b't' if LINUX => {
                        let value = match &flags[i + 1..] {
                            [] => args
                                .next()
                                .ok_or_else(|| usage("option requires an argument -- 't'"))?,
                            rest => OsStr::from_bytes(rest).to_owned(),
                        };
                        opts.seconds = Some(
                            bu_initctl::seconds(value.as_bytes())
                                .ok_or_else(|| usage("invalid number of seconds"))?,
                        );
                        break;
                    }
                    b'f' | b'F' | b'n' | b't' => {
                        return Err(io::Error::other(format!(
                            "option -{} is not supported",
                            char::from(f)
                        )));
                    }
                    _ => return Err(usage(format!("invalid option -- '{}'", f.escape_ascii()))),
                }
            }
        }
        if opts.power.is_some() && opts.action != Some(b'h') {
            return Err(usage(
                "-H and -P flags can only be used along with -h flag.",
            ));
        }
        let mut words = words.into_iter();
        if !opts.cancel {
            let time = words.next().ok_or_else(|| usage("time required"))?;
            let now = bu_utmp::date(&bu_utmp::zone(), bu_utmp::now(), "%H:%M");
            let clock = minutes(now.as_bytes(), 0).ok_or(io::Error::other("cannot read clock"))?;
            opts.delay = minutes(time.as_bytes(), clock).ok_or_else(|| usage("invalid time"))?;
        }
        for arg in words {
            opts.message
                .extend(bu_utmp::message::printable(arg.as_bytes()));
            opts.message.push(b' ');
        }
        Ok(opts)
    }
    fn stop(&self) -> Option<Stop> {
        (!self.warn && !self.cancel).then_some(match (self.action, self.power) {
            (Some(b'r'), _) => Stop::Restart,
            (Some(b'h'), Some(b'P')) => Stop::PowerOff,
            (Some(b'h'), Some(b'H')) => Stop::Halt,
            (Some(b'h'), _) => Stop::Down,
            _ => Stop::Maintenance,
        })
    }
    /// How each notice begins.
    fn heading(&self) -> Vec<u8> {
        let (sender, line) = self.sender.clone().unwrap_or_else(bu_utmp::message::sender);
        let mut out = b"\r\nBroadcast message from ".to_vec();
        out.extend(sender);
        // The name of a terminal, if there is one.
        if line != b"?" {
            out.extend([b" (".as_slice(), &line, b")"].concat());
        }
        out.extend(format!(" ({}):\r\n\r\n", date(0)).into_bytes());
        out
    }
    /// What each terminal gets when `left` minutes are left.
    fn notice(&self, left: u32) -> Vec<u8> {
        let mut out = self.heading();
        if !self.message.is_empty() {
            out.extend_from_slice(&self.message);
            out.extend_from_slice(b"\r\n");
        }
        if self.cancel {
            return out;
        }
        let what = match self.action {
            Some(b'r') => "for reboot",
            Some(_) => "for system halt",
            None => "to maintenance mode",
        };
        let (going, when) = match left {
            0 => ("down", "NOW".to_owned()),
            1 => ("DOWN", "in 1 minute".to_owned()),
            _ => ("DOWN", format!("in {left} minutes")),
        };
        out.extend(format!("\rThe system is going {going} {what} {when}!\r\n").into_bytes());
        out
    }
    fn broadcast(&self, left: u32) {
        tell_all(&self.notice(left));
    }
    /// What each terminal gets when the shutdown that it was told of fails.
    fn failure(&self, why: &io::Error) -> Vec<u8> {
        let mut out = self.heading();
        out.extend(format!("\rThe shutdown failed: {}\r\n", bu_sys::errno::reason(why)).into_bytes());
        out
    }
    fn tell_failure(&self, why: &io::Error) {
        // First the terminals, because a log that is stopped can hold this up.
        tell_all(&self.failure(why));
        /// The facility daemon and the level err of syslog(3).
        const PRIORITY: u8 = 3 << 3 | 3;
        let text = format!("The shutdown failed: {}", bu_sys::errno::reason(why));
        let tag = format!("shutdown[{}]", std::process::id());
        let _ = bu_syslog::local(PRIORITY, tag.as_bytes(), text.as_bytes());
    }
    /// `run` in the process of a countdown. Once it counts, nobody reads what it writes, so a
    /// failure goes to the system log and to the terminals. The lock, the socket, and the file with
    /// the process ID are gone by then.
    fn count_down(&self, system: &mut System) -> io::Result<()> {
        let result = self.run(system);
        if let Some(why) = result.as_ref().err().filter(|_| system.counts) {
            (system.failed)(self, why);
        }
        result
    }
    /// Whether the terminals hear that `left` minutes are left.
    fn tells(&self, left: u32) -> bool {
        if left == self.delay && left < 15 {
            return true;
        }
        match self.quiet {
            b'Q' => false,
            b'q' => left.is_multiple_of(60) || matches!(left, 10 | 5),
            _ => {
                left <= 10
                    || left.is_multiple_of(match left {
                        ..=60 => 15,
                        ..=180 => 30,
                        _ => 60,
                    })
            }
        }
    }
    fn run(&self, system: &mut System) -> io::Result<()> {
        let socket = system.dir.join("cancel");
        if self.cancel {
            let mut cancel = UnixStream::connect(socket)
                .map_err(|_| io::Error::other("cannot find pid of running shutdown."))?;
            let mut ack = [0];
            cancel.read_exact(&mut ack)?;
            if !self.message.is_empty() {
                (system.broadcast)(self, 0);
            }
            return Ok(());
        }
        if (!self.warn || self.delay != 0) && !system.root {
            return Err(usage("you must be root to do that!"));
        }
        if self.allowed && !system.allows() {
            return Err(io::Error::other("no authorized users logged in"));
        }
        // Nobody is told about a stop that no init would carry out.
        let stop = self.stop();
        if stop.is_some() {
            (system.ready)()?;
        }
        // Until the end, so that there is one shutdown at a time.
        let lock = if system.root {
            let lock = lock(&system.dir)?;
            system.alone()?;
            Some(lock)
        } else {
            None
        };
        if stop.is_some() || self.delay != 0 {
            hold_signals()?;
        }
        let mut checks = Made::default();
        if stop.is_some() {
            for (asked, name) in [
                (self.skip_check, "fastboot"),
                (self.force_check, "forcefsck"),
            ] {
                if asked {
                    checks.create(&system.top.join(name), b"")?;
                }
            }
        }
        if self.delay != 0 {
            let started = || {
                system.counts = true;
                (system.started)()
            };
            let end = wait_for_cancel(self, &socket, &system.nologin, &system.pid, started, |left| {
                (system.broadcast)(self, left)
            })?;
            if let End::Cancelled(peer) = end {
                return cancelled(checks, lock, peer);
            }
        }
        (system.broadcast)(self, 0);
        let Some(stop) = stop else {
            return cancelled(checks, lock, None);
        };
        // An interrupt still counts until init is asked.
        if !interrupted() {
            let asked = (system.ask)(stop, self.seconds);
            if asked.is_ok() {
                checks.keep();
                return asked;
            }
            if !interrupted() {
                return asked;
            }
        }
        cancelled(checks, lock, None)
    }
}

/// Send a notice to every terminal that somebody has logged in on.
fn tell_all(notice: &[u8]) {
    // This runs in the same process, so that the broadcast does not depend on
    // another system's wall(1), and a terminal that is stopped holds nothing up.
    if wall::send(notice, Duration::from_secs(1)).is_err() {
        bu_sys::eprintln!("shutdown: could not broadcast warning")
    }
}

/// The local time in this many minutes, as ctime(3) writes it.
fn date(minutes: u32) -> String {
    let seconds = bu_utmp::now() + i64::from(minutes) * 60;
    bu_utmp::date(&bu_utmp::zone(), seconds, "%a %b %e %H:%M:%S %Y")
}

/// Whether root or one of these users has logged in on a virtual console.
fn at_console(records: &[bu_utmp::Record], allow: &[u8]) -> bool {
    let console = |line: &[u8]| {
        line.strip_prefix(b"tty")
            .is_some_and(|n| n.first().is_some_and(u8::is_ascii_digit))
    };
    records.iter().any(|r| {
        r.active()
            && console(&r.line)
            && (r.user == b"root"
                || allow
                    .split(|&b| b == b'\n')
                    .any(|name| !name.starts_with(b"#") && name == r.user))
    })
}

/// Files that this shutdown made, and that go away with it.
#[derive(Default)]
struct Made(Vec<PathBuf>);
impl Made {
    /// A file that is there already stays as it is, and stays afterwards. Say whether
    /// this one is ours.
    fn create(&mut self, path: &Path, text: &[u8]) -> io::Result<bool> {
        match File::create_new(path) {
            Ok(mut file) => {
                self.0.push(path.to_owned());
                file.write_all(text)?;
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    }
    fn keep(mut self) {
        self.0.clear();
    }
}
impl Drop for Made {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// Leave nothing behind before anybody hears of it: whoever cancelled this shutdown can
/// start another one at once, even while nobody reads our output.
fn cancelled(checks: Made, lock: Option<File>, peer: Option<UnixStream>) -> io::Result<()> {
    drop(checks);
    drop(lock);
    if let Some(mut peer) = peer {
        // It is cancelled, even if the other side is gone.
        let _ = peer.write_all(b"1");
    }
    bu_sys::stdout().write_all(b"\r\nShutdown cancelled.\r\n")
}

/// What a shutdown reaches outside this process.
struct System {
    dir: PathBuf,
    /// Where the next start looks for fastboot and forcefsck.
    top: PathBuf,
    nologin: PathBuf,
    /// The file for the process ID of a countdown, where there is one.
    pid: Option<PathBuf>,
    allow: PathBuf,
    root: bool,
    /// Whether an init that takes requests is there.
    ready: fn() -> io::Result<()>,
    ask: fn(Stop, Option<i32>) -> io::Result<()>,
    broadcast: Broadcast,
    /// Tell the process that started this one that the countdown runs, and can be cancelled.
    started: fn(),
    /// Whether it did so.
    counts: bool,
    /// Tell of a countdown that failed.
    failed: Failed,
}
type Broadcast = Box<dyn FnMut(&Options, u32)>;
type Failed = Box<dyn FnMut(&Options, &io::Error)>;
impl System {
    fn this() -> Self {
        Self {
            dir: DIR.into(),
            top: "/".into(),
            nologin: NOLOGIN.into(),
            pid: LINUX.then(|| "/run/shutdown.pid".into()),
            allow: "/etc/shutdown.allow".into(),
            root: bu_sys::user_ids().1 == 0,
            ready: bu_initctl::ready,
            ask: Stop::ask,
            broadcast: Box::new(Options::broadcast),
            started: || (),
            counts: false,
            failed: Box::new(Options::tell_failure),
        }
    }
    /// The shutdown of sysvinit knows nothing of our lock. Its countdown, like ours, has
    /// its process ID in the file, which it needs to be cancelled. Any other file is left
    /// over, from a countdown that was killed, and goes away: it must never keep the
    /// machine from being shut down.
    fn alone(&self) -> io::Result<()> {
        let Some(path) = &self.pid else {
            return Ok(());
        };
        let mut file = match File::open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        };
        let written = file.metadata()?.modified()?;
        let mut text = Vec::new();
        file.read_to_end(&mut text)?;
        let id = number(text.trim_ascii()).filter(|&id| id != std::process::id());
        if id.is_some_and(|id| counts_down(id, written)) {
            return Err(already());
        }
        fs::remove_file(path)
    }
    /// Without a list of users, everybody may.
    fn allows(&self) -> bool {
        match fs::read(&self.allow) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(_) => false,
            Ok(list) => bu_utmp::current(None).is_ok_and(|records| at_console(&records, &list)),
        }
    }
}

/// Whether this process is the shutdown that wrote its ID to a file at that time, and not
/// one that got the ID later. Where the kernel does not say so, it is not.
fn counts_down(id: u32, written: SystemTime) -> bool {
    // Both times are rounded, the one of the process to a tick.
    const ROUNDING: Duration = Duration::from_secs(1);
    let Ok(process) = bu_proc::Proc::new("/").stat(id) else {
        return false;
    };
    let ended = matches!(process.state, b'Z' | b'X');
    if ended || process.comm != b"shutdown" {
        return false;
    }
    // Field 22 of proc_pid_stat(5) is when it started, on the clock that boot_time reads.
    let started = process
        .field(22)
        .and_then(|ticks| u64::try_from(ticks).ok());
    let (Some(ticks), Ok(now)) = (started, bu_sys::klog::boot_time()) else {
        return false;
    };
    let started = Duration::from_millis(ticks * 1000 / bu_proc::USER_HZ);
    let now = Duration::new(now.tv_sec as u64, now.tv_nsec as u32);
    let age = now.saturating_sub(started);
    let since = SystemTime::now().duration_since(written);
    since.unwrap_or_default() <= age + ROUNDING
}

fn already() -> io::Error {
    io::Error::other("already running.")
}
fn lock(dir: &Path) -> io::Result<File> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        result => result?,
    }
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("lock"))?;
    bu_sys::lock_exclusive(lock.as_fd()).map_err(|error| match error.kind() {
        io::ErrorKind::WouldBlock => already(),
        _ => error,
    })?;
    Ok(lock)
}
/// These cancel a shutdown.
const CANCEL: [i32; 2] = [SIGINT, SIGTERM];
fn hold_signals() -> io::Result<()> {
    // The shutdown comes though its terminal is gone.
    for sig in [SIGHUP, SIGQUIT] {
        sigaction(sig, Some(&Sigaction::ignore()), None)?;
    }
    for sig in CANCEL {
        sigaction(sig, Some(&Sigaction::counted()), None)?;
    }
    Ok(())
}
fn interrupted() -> bool {
    CANCEL.iter().any(|&sig| bu_sys::handlers::caught(sig) != 0)
}

/// How a countdown ends.
enum End {
    Deadline,
    /// By a signal, or by this shutdown -c, which waits for an answer.
    Cancelled(Option<UnixStream>),
}
fn wait_for_cancel(
    opts: &Options,
    socket: &Path,
    block: &Path,
    pid: &Option<PathBuf>,
    started: impl FnOnce(),
    mut broadcast: impl FnMut(u32),
) -> io::Result<End> {
    let _ = fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    let mut made = Made(vec![socket.to_owned()]);
    if let Some(path) = pid {
        // It was not there a moment ago.
        if !made.create(path, format!("{}\n", std::process::id()).as_bytes())? {
            return Err(already());
        }
    }
    started();
    let start = Instant::now();
    let total = u64::from(opts.delay) * 60;
    let mut told = None;
    let mut blocked = false;
    loop {
        if interrupted() {
            return Ok(End::Cancelled(None));
        }
        let left = total.saturating_sub(start.elapsed().as_secs()).div_ceil(60) as u32;
        if left == 0 {
            return Ok(End::Deadline);
        }
        if left <= 5 && !blocked {
            let when = date(left);
            let mut text = format!("\rThe system is going down on {when}\n\r\n").into_bytes();
            if !opts.message.is_empty() {
                text.extend_from_slice(&opts.message);
                text.extend_from_slice(b"\r\n");
            }
            made.create(block, &text)?;
            blocked = true;
        }
        if told != Some(left) && opts.tells(left) {
            broadcast(left)
        }
        told = Some(left);
        if interrupted() {
            return Ok(End::Cancelled(None));
        }
        let next = Duration::from_secs(total - u64::from(left - 1) * 60);
        let wait = next.saturating_sub(start.elapsed());
        let asked = match bu_sys::screen::poll_input(Some(listener.as_fd()), wait) {
            // The signal is looked at above.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => false,
            result => result?,
        };
        if asked {
            let (peer, _) = listener.accept()?;
            return Ok(End::Cancelled(Some(peer)));
        }
    }
}

/// The first word of a shutdown that counts down for another one. Then come the sender, the
/// terminal, and the minutes, and the words of the other one.
const COUNTDOWN: &str = "--countdown";
/// What it writes when it counts. Until then it writes why it does not.
const STARTED: u8 = 0;

/// Count down in a process of its own, which goes on when the terminal is gone, and return as soon
/// as it can be cancelled.
fn detach(opts: &Options, args: &[OsString]) -> io::Result<ExitCode> {
    let at = bu_utmp::now() + i64::from(opts.delay) * 60;
    let when = bu_utmp::date(&bu_utmp::zone(), at, "%a %Y-%m-%d %H:%M:%S %Z");
    let what = if opts.action == Some(b'r') { "Reboot" } else { "Shutdown" };
    let (sender, line) = bu_utmp::message::sender();
    let (mut said, says) = io::pipe()?;
    let mut command = bu_sys::again("shutdown")?;
    command
        .arg(COUNTDOWN)
        .args([OsStr::from_bytes(&sender), OsStr::from_bytes(&line)])
        .arg(opts.delay.to_string())
        .args(args)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(says.try_clone()?)
        .stderr(says);
    bu_sys::launch::new_session(&mut command, false);
    let mut countdown = command.spawn()?;
    // The write ends that this process has would hide the end of the other one.
    drop(command);
    let mut why = Vec::new();
    let mut byte = [0];
    while said.read(&mut byte)? != 0 {
        if byte[0] == STARTED {
            bu_sys::eprintln!("{what} scheduled for {when}, use 'shutdown -c' to cancel.");
            return Ok(ExitCode::SUCCESS);
        }
        why.push(byte[0]);
    }
    let _ = io::stderr().write_all(&why);
    let status = countdown.wait()?;
    Ok(if status.success() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// Do what the words ask for.
fn start(args: Vec<OsString>) -> io::Result<ExitCode> {
    let mut system = System::this();
    let opts = match &args[..] {
        [first, sender, line, delay, args @ ..] if first == COUNTDOWN => {
            system.started = || {
                let _ = io::stdout().write_all(&[STARTED]).and_then(|()| io::stdout().flush());
            };
            let opts = Options {
                sender: Some((sender.as_bytes().to_vec(), line.as_bytes().to_vec())),
                // The clock may have gone on to another minute since the other one read it.
                delay: number(delay.as_bytes()).ok_or_else(|| usage("invalid time"))?,
                ..Options::parse(args.iter().cloned())?
            };
            return opts.count_down(&mut system).map(|()| ExitCode::SUCCESS);
        }
        _ => {
            let opts = Options::parse(args.iter().cloned())?;
            if !opts.cancel && opts.delay != 0 {
                return detach(&opts, &args);
            }
            opts
        }
    };
    opts.run(&mut system).map(|()| ExitCode::SUCCESS)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut args = argv.skip(1).peekable();
    if args.peek().is_some_and(|a| a == "--help") {
        return bu_sys::finish("shutdown", writeln!(bu_sys::stdout(), "{HELP}"));
    }
    if args.peek().is_some_and(|a| a == "--version") {
        return bu_sys::finish(
            "shutdown",
            bu_diag::print_version("shutdown", env!("CARGO_PKG_VERSION")),
        );
    }
    // The stop that was asked for comes, whether or not somebody reads the messages.
    let result = bu_sys::outlive_reader()
        .and_then(|()| start(args.collect()));
    if let Some(Usage(message)) = result
        .as_ref()
        .err()
        .and_then(|e| e.get_ref())
        .and_then(|e| e.downcast_ref::<Usage>())
    {
        let _ = writeln!(io::stderr(), "shutdown: {message}\n{HELP}");
        return ExitCode::FAILURE;
    }
    match result {
        Ok(status) => status,
        result => bu_sys::finish("shutdown", result.map(|_| ())),
    }
}
