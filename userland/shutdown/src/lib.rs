//! SysV shutdown(8). A foreground countdown owns the cancellation socket.
#![forbid(unsafe_code)]
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::DirBuilderExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};
#[cfg(test)]
mod tests;

const HELP:&str="Usage: shutdown [-k] [-r | -h [-H | -P]] TIME [MESSAGE...]\n       shutdown -c [MESSAGE...]\nUse now, minutes, +minutes, +hours:mm, or local hh:mm. Default to maintenance.\n-r restarts, -h halts, -H keeps power on, and -P turns it off.\n-k only broadcasts warnings. -c cancels a countdown.\n-q reduces notices and -Q leaves only the last one.";
/// Where a countdown keeps its lock and the socket that cancels it. Its parent
/// exists on every system this runs on.
#[cfg(target_os = "breenix")]
const DIR: &str = "/run/breenix/shutdown";
#[cfg(target_os = "linux")]
const DIR: &str = "/run/shutdown";
#[cfg(not(any(target_os = "breenix", target_os = "linux")))]
const DIR: &str = "/var/run/shutdown";
const NOLOGIN: &str = "/run/nologin";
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
    quiet: u8,
    delay: u32,
    message: Vec<u8>,
}
impl Options {
    /// Options may stand anywhere, so that `shutdown now -k` only warns.
    fn parse(args: impl Iterator<Item = OsString>) -> io::Result<Self> {
        let mut opts = Self::default();
        let mut words = Vec::new();
        let mut ended = false;
        for arg in args {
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
            for &f in flags {
                match f {
                    b'h' | b'r' => opts.action = Some(f),
                    b'P' | b'H' => opts.power = Some(f),
                    b'k' => opts.warn = true,
                    b'c' => opts.cancel = true,
                    b'q' | b'Q' => opts.quiet = f,
                    b'a' | b'f' | b'F' | b'n' | b't' => {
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
            if !opts.message.is_empty() {
                opts.message.push(b' ')
            }
            opts.message.extend_from_slice(arg.as_bytes());
        }
        Ok(opts)
    }
    fn request(&self) -> Option<&'static str> {
        if self.warn || self.cancel {
            return None;
        }
        Some(match self.action {
            Some(b'r') => "shutdown reboot",
            Some(b'h') if self.power == Some(b'P') => "shutdown poweroff",
            Some(b'h') => "shutdown halt",
            _ => "runlevel S",
        })
    }
    fn broadcast(&self, left: u32) {
        let when = if self.cancel {
            "cancelled".to_owned()
        } else if left == 0 {
            "now".to_owned()
        } else {
            format!("in {left} minutes")
        };
        // Separate operands keep wall from treating a message as a file. wall
        // runs in this process, so the broadcast is the same on Breenix, Linux, and macOS
        // and does not depend on another system's wall(1) or its options.
        let argv = ["wall", "-t", "1", "--", "System shutdown", when.as_str()]
            .into_iter()
            .map(OsString::from)
            .chain([OsStr::from_bytes(&self.message).to_owned()]);
        if wall::main(argv) != ExitCode::SUCCESS {
            bu_sys::eprintln!("shutdown: could not broadcast warning")
        }
    }
    fn run(&self, system: &mut System) -> io::Result<()> {
        let socket = system.dir.join("cancel");
        if self.cancel {
            let mut cancel = UnixStream::connect(socket)
                .map_err(|_| io::Error::other("cannot find pid of running shutdown."))?;
            let mut ack = [0];
            std::io::Read::read_exact(&mut cancel, &mut ack)?;
            (system.broadcast)(self, 0);
            return Ok(());
        }
        if (!self.warn || self.delay != 0) && !system.root {
            return Err(usage("you must be root to do that!"));
        }
        // Nobody is told about a stop that no init would carry out.
        if self.request().is_some() {
            (system.ready)()?;
        }
        if self.delay != 0
            && wait_for_cancel(self, &system.dir, &socket, &system.nologin, |left| {
                (system.broadcast)(self, left)
            })?
        {
            return cancelled();
        }
        (system.broadcast)(self, 0);
        match self.request() {
            Some(line) => (system.send)(line),
            None => cancelled(),
        }
    }
}

fn cancelled() -> io::Result<()> {
    bu_sys::stdout().write_all(b"\r\nShutdown cancelled.\r\n")
}

/// What a shutdown reaches outside this process.
struct System {
    dir: PathBuf,
    nologin: PathBuf,
    root: bool,
    /// Whether an init that takes requests is there.
    ready: fn() -> io::Result<()>,
    send: fn(&str) -> io::Result<()>,
    broadcast: Broadcast,
}
type Broadcast = Box<dyn FnMut(&Options, u32)>;
impl System {
    fn this() -> Self {
        Self {
            dir: DIR.into(),
            nologin: NOLOGIN.into(),
            root: bu_sys::user_ids().1 == 0,
            ready: bu_initctl::ready,
            send: bu_initctl::send,
            broadcast: Box::new(Options::broadcast),
        }
    }
}

struct Countdown<'a> {
    socket: &'a Path,
    nologin: Option<&'a Path>,
}
impl Drop for Countdown<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.nologin {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_file(self.socket);
    }
}
fn wait_for_cancel(
    opts: &Options,
    dir: &Path,
    socket: &Path,
    block: &Path,
    mut broadcast: impl FnMut(u32),
) -> io::Result<bool> {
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
        io::ErrorKind::WouldBlock => io::Error::other("already running."),
        _ => error,
    })?;
    let _ = fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    use bu_sys::signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGTERM};
    let signals = [SIGHUP, SIGINT, SIGTERM];
    let mut state = Countdown {
        socket,
        nologin: None,
    };
    for sig in signals {
        sigaction(sig, Some(&Sigaction::counted()), None)?;
    }
    let start = Instant::now();
    let total = u64::from(opts.delay) * 60;
    loop {
        if signals
            .iter()
            .any(|&sig| bu_sys::handlers::caught(sig) != 0)
        {
            return Ok(true);
        }
        let left = total.saturating_sub(start.elapsed().as_secs()).div_ceil(60) as u32;
        if left == 0 {
            return Ok(false);
        }
        if left <= 5 && state.nologin.is_none() && !opts.warn {
            match File::create_new(block) {
                Ok(mut f) => {
                    state.nologin = Some(block);
                    writeln!(f, "System shutdown pending")?;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            }
        }
        let notice = match opts.quiet {
            b'Q' => false,
            b'q' => left.is_multiple_of(60) || matches!(left, 10 | 5),
            _ => left == opts.delay || left <= 10 || left.is_multiple_of(15),
        };
        if notice {
            broadcast(left)
        }
        if signals
            .iter()
            .any(|&sig| bu_sys::handlers::caught(sig) != 0)
        {
            return Ok(true);
        }
        let next = Duration::from_secs(total - u64::from(left - 1) * 60);
        let wait = next.saturating_sub(start.elapsed());
        let asked = match bu_sys::screen::poll_input(Some(listener.as_fd()), wait) {
            // The signal is looked at above.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => false,
            result => result?,
        };
        if asked {
            let (mut peer, _) = listener.accept()?;
            drop(state);
            peer.write_all(b"1")?;
            return Ok(true);
        }
    }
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
        .and_then(|()| Options::parse(args))
        .and_then(|o| o.run(&mut System::this()));
    if let Some(Usage(message)) = result
        .as_ref()
        .err()
        .and_then(|e| e.get_ref())
        .and_then(|e| e.downcast_ref::<Usage>())
    {
        let _ = writeln!(io::stderr(), "shutdown: {message}\n{HELP}");
        return ExitCode::FAILURE;
    }
    bu_sys::finish("shutdown", result)
}
