//! Relay between two addresses. See socat(1), OPTIONS and ADDRESS TYPES.
#![forbid(unsafe_code)]
mod address;
mod any;
mod channel;
mod lex;
mod log;
mod options;
mod program;
mod queue;
mod readline;
mod relay;
mod secure;
mod socket;
mod terminal;
use address::{path, Cleanup, Use};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    handlers::caught,
    shell::{self, Fork},
    signal::{sigaction, Sigaction, Signal, SignalSet, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1},
};
use log::*;
use options::{integer, seconds, Options};
use relay::Settings;
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Write},
    os::{
        fd::BorrowedFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::Path,
    process::ExitCode,
    sync::mpsc,
    time::{Duration, Instant},
};

const HELP: &str = "Usage: socat [OPTIONS] ADDRESS ADDRESS
Relay bytes both ways between two addresses.
-u, -U          only from left to right, or only from right to left
-b SIZE         transfer at most this many bytes at a time (8192)
-t SECONDS      after one end has finished, wait this long for the other (0.5)
-T SECONDS      stop after this long without data
-4, -6, -0      prefer IPv4, IPv6, or neither
-v, -x          show the data on standard error, as text, in hexadecimal, or both
-r FILE, -R FILE  also write the data from left to right, or from right to left
-d...           show warnings, notices (-d -d), information, and debugging
-ls, -lf FILE, -ly, -lm  log to standard error, a file, or the system log
-lp NAME, -lu, -lh  log with this name, with microseconds, or with the host
-L FILE, -W FILE  hold a lock file, and fail or wait if there is one

--statistics    log how much was transferred
-V, -h, -hh     show the version, this help, or also the address options

An ADDRESS is TYPE:PARAMETER...,OPTION[=VALUE]... Two of them joined with !!
are read and written separately. A number is FD, and a path is GOPEN.
Address types:";

/// The version of the original that programs see in SOCAT_VERSION.
const COMPARED: &str = "1.8.0.3";

#[derive(Clone, Copy, PartialEq)]
enum Family {
    V4,
    V6,
    Any,
}

/// Hold back the signals that socat catches. Returns the old mask.
fn hold_signals() -> io::Result<SignalSet> {
    let mut set = SignalSet::default();
    for signal in [
        Signal::HUP,
        Signal::INT,
        Signal::QUIT,
        Signal::TERM,
        Signal::USR1,
    ] {
        set.insert(signal);
    }
    set.block()
}

/// The signal that has asked socat to stop, if one has.
fn stopping() -> Option<i32> {
    [SIGTERM, SIGQUIT, SIGHUP, SIGINT]
        .into_iter()
        .find(|&signal| caught(signal) != 0)
}

/// Do something that can wait without end, such as opening a FIFO. It holds up
/// only a thread, so that a signal stops socat also when it came just before
/// the wait, which it then cannot interrupt.
fn waited<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (send, receive) = mpsc::channel();
    let thread = std::thread::Builder::new().spawn(move || {
        let _ = send.send(work());
    })?;
    loop {
        match receive.recv_timeout(Duration::from_millis(100)) {
            Err(mpsc::RecvTimeoutError::Timeout) if stopping().is_none() => {}
            Err(e) => return Err(io::Error::other(e)),
            Ok(result) => {
                // A later fork needs a process with one thread.
                let _ = thread.join();
                return result;
            }
        }
    }
}

struct Context {
    log: Log,
    family: Family,
    /// The most that is read at once.
    block: usize,

    cleanups: Vec<Cleanup>,
    /// The process that the user started, and the one that has this transfer.
    main_id: u32,
    own_id: u32,
    children: Vec<i32>,
    programs: program::Programs,
    variables: Vec<(String, OsString)>,
    guarded: bool,
    last_attempt: bool,
}
impl Context {
    fn new() -> Self {
        let id = std::process::id();
        Self {
            log: Log::new(),
            family: Family::V4,
            block: 8192,

            cleanups: Vec::new(),
            main_id: id,
            own_id: id,
            children: Vec::new(),
            programs: Default::default(),
            variables: Vec::new(),
            guarded: false,
            last_attempt: true,
        }
    }
    /// From here on a signal ends the wait it comes in, so that socat can
    /// clean up. Before this it ends the process.
    fn guard(&mut self) -> Result<()> {
        if !std::mem::replace(&mut self.guarded, true) {
            for signal in [SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1] {
                let mut old = Sigaction::default();
                sigaction(signal, None, Some(&mut old))?;
                // nohup keeps its effect. A shell that ignores SIGINT for a
                // background job does not, as with the original.
                if signal != SIGHUP || old.handler != bu_sys::signal::SIG_IGN {
                    sigaction(signal, Some(&Sigaction::counted()), None)?;
                }
            }
        }
        Ok(())
    }
    /// Undo guard for a process that is about to become another program. The
    /// signals are held back, and MASK is how it was before. One that came
    /// earlier still ends the process, so that none is lost on the way.
    fn release(&mut self, mask: SignalSet) -> Result<()> {
        if std::mem::take(&mut self.guarded) {
            for signal in [SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1] {
                let mut old = Sigaction::default();
                sigaction(signal, None, Some(&mut old))?;
                if old.handler != bu_sys::signal::SIG_IGN {
                    sigaction(signal, Some(&Sigaction::default_action()), None)?;
                }
            }
        }
        self.check()?;
        Ok(mask.restore()?)
    }
    /// How often SIGUSR1 has asked for statistics.
    fn asked(&self) -> u32 {
        caught(SIGUSR1)
    }
    /// Fails after a signal that stops socat.
    fn check(&mut self) -> Result<()> {
        let Some(signal) = stopping() else {
            return Ok(());
        };
        let level = match signal {
            SIGTERM => Warning,
            SIGQUIT => Error,
            _ => Notice,
        };
        self.log.say(level, format!("exiting on signal {signal}"));
        Err(Failure {
            text: Vec::new(),
            status: 128 + signal as u8,
        })
    }
    fn pause(&mut self, time: Duration) -> Result<()> {
        let end = Instant::now() + time;
        loop {
            self.check()?;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            let _ = wait_ready(&mut [], Some(left.min(Duration::from_secs(1))));
        }
    }
    /// Wait for input, until LIMIT if there is one. Children that end in the
    /// meantime are collected.
    fn readable(&mut self, fd: BorrowedFd<'_>, limit: Option<Instant>) -> Result<bool> {
        loop {
            self.check()?;
            self.collect();
            let mut wait = Duration::from_secs(1);
            if let Some(limit) = limit {
                let left = limit.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(false);
                }
                wait = wait.min(left);
            }
            let mut fds = [Ready::new(fd, true, false)];
            match wait_ready(&mut fds, Some(wait)) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e.into()),
                _ if fds[0].ready => return Ok(true),
                _ => {}
            }
        }
    }
    fn collect(&mut self) {
        self.children
            .retain(|&id| matches!(shell::wait(id, false, false), Ok(None)));
    }
    /// Wait until max-children lets another connection in.
    fn wait_for_room(&mut self, o: &Options) -> Result<()> {
        self.collect();
        let Some(most) = o.number("max-children") else {
            return Ok(());
        };
        loop {
            self.collect();
            if (self.children.len() as i64) < most.max(1) {
                return Ok(());
            }
            self.pause(Duration::from_millis(20))?;
        }
    }
    /// Start a process for a connection. True in the new one. When the system
    /// has no room for one, the connection is lost, but not the service.
    fn fork_for(&mut self, _: &Options) -> Result<bool> {
        match shell::fork() {
            Ok(Fork::Child) => {
                self.in_child();
                self.own_id = std::process::id();
                Ok(true)
            }
            Ok(Fork::Parent(id)) => {
                self.log
                    .say(Notice, format!("forked off child process {id}"));
                self.children.push(id);
                Ok(false)
            }
            Err(e) => {
                let text = format!("fork(): {}", bu_inet::reason(&e));
                if !matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::OutOfMemory
                ) {
                    return Err(fail(text));
                }
                self.log.say(Warning, text);
                self.pause(Duration::from_millis(100))?;
                Ok(false)
            }
        }
    }
    /// What the first process made stays its own.
    fn in_child(&mut self) {
        self.cleanups.clear();
        self.children.clear();
        self.programs = Default::default();
    }
    /// Set a variable for the programs, whose name gets the prefix.
    fn set(&mut self, name: &str, value: OsString) {
        self.variables.retain(|(n, _)| n != name);
        self.variables.push((name.to_owned(), value));
    }
    fn variables(&self) -> Vec<(OsString, OsString)> {
        let own = [
            ("PID", self.own_id.to_string().into()),
            ("PPID", self.main_id.to_string().into()),
            ("VERSION", COMPARED.into()),
        ];
        let own = own.into_iter().map(|(n, v)| (n.to_owned(), v));
        own.chain(self.variables.iter().cloned())
            .map(|(name, value)| {
                let mut full = self.log.name.to_ascii_uppercase();
                full.push(b'_');
                full.extend(name.bytes());
                (OsString::from_vec(full), value)
            })
            .collect()
    }
    /// Hold a lock file until the end.
    fn lock(&mut self, file: &Path, wait: bool) -> Result<()> {
        loop {
            match File::create_new(file) {
                Ok(mut lock) => {
                    self.cleanups.push(Cleanup::new(file)?);
                    self.guard()?;
                    writeln!(lock, "{}", std::process::id())?;
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && wait => {
                    self.pause(Duration::from_millis(100))?;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(fail(format!(
                        "could not obtain lock \"{}\"",
                        file.display()
                    )));
                }
                Err(e) => {
                    return Err(fail(format!(
                        "open(\"{}\"): {}",
                        file.display(),
                        bu_inet::reason(&e)
                    )));
                }
            }
        }
    }
    fn clean(&mut self) {
        self.programs.stop_all(&mut self.log);
        for entry in self.cleanups.drain(..) {
            entry.remove();
        }
    }
}

fn facility(name: &[u8]) -> Result<u8> {
    let name = if name.is_empty() { b"daemon" } else { name };
    bu_syslog::priority(&[name, b".debug"].concat())
        .map(|p| p & !7)
        .ok_or_else(|| fail(format!("unknown syslog facility \"{}\"", show(name))))
}

fn append(name: &[u8]) -> Result<File> {
    File::options()
        .append(true)
        .create(true)
        .open(path(name))
        .map_err(|e| fail(format!("open(\"{}\"): {}", show(name), bu_inet::reason(&e))))
}

fn run(ctx: &mut Context, argv: impl Iterator<Item = OsString>) -> Result<()> {
    let mut s = Settings {
        dumps: [None, None],
        idle: None,
        grace: Duration::from_millis(500),
        text: false,
        hex: false,
        statistics: false,
    };
    let mut active = [true; 2];
    let mut addresses: Vec<OsString> = Vec::new();
    let mut descriptors = false;
    let mut lock = None;
    let mut level = 0;
    let unknown = |a: &[u8]| {
        fail(format!(
            "unknown option \"{}\"; use option \"-h\" for help",
            show(a)
        ))
    };
    let mut args = argv.skip(1);
    while let Some(arg) = args.next() {
        let a = arg.as_bytes();
        if a == b"--" {
            addresses.extend(args);
            break;
        }
        if !a.starts_with(b"-")
            || matches!(a, b"-")
            || a.starts_with(b"-,")
            || a.starts_with(b"-!!")
        {
            addresses.push(arg);
            addresses.extend(args);
            break;
        }
        match a {
            b"-V" | b"--version" => {
                return Ok(writeln!(
                    io::stdout(),
                    "{}\nTCP UDP UNIX PTY FILE EXEC SOCKS PROXY OPENSSL",
                    bu_diag::version_line("socat", env!("CARGO_PKG_VERSION"))
                )?);
            }
            b"-h" | b"-?" | b"-hh" | b"-??" | b"-hhh" | b"-???" | b"--help" => {
                let mut out = format!("{HELP}\n");
                for line in address::TYPES {
                    out.push_str(&format!("  {line}\n"));
                }
                if (3..=4).contains(&a.len()) {
                    out.push_str("Address options, each with its other names:\n");
                    for names in options::names() {
                        out.push_str(&format!("  {names}\n"));
                    }
                    out.push_str("  b0 to b4000000 (a baud rate)\n");
                }
                return Ok(io::stdout().write_all(out.as_bytes())?);
            }
            b"-u" => active = [true, false],
            b"-U" => active = [false, true],
            b"-4" => ctx.family = Family::V4,
            b"-6" => ctx.family = Family::V6,
            b"-0" => ctx.family = Family::Any,

            b"-D" => descriptors = true,
            b"-ls" => ctx.log.target = Target::Stderr,
            b"-lu" => ctx.log.micros = true,
            b"-lh" => {
                ctx.log.host = Some(
                    std::env::var_os("HOSTNAME")
                        .map(OsStringExt::into_vec)
                        .unwrap_or_else(host_name),
                );
            }
            b"-v" => s.text = true,
            b"-x" => s.hex = true,
            b"-S" | b"--statistics" => s.statistics = true,
            _ if a.starts_with(b"-d") => {
                level = match &a[2..] {
                    b"0" => -1,
                    [n @ b'1'..=b'4'] => i32::from(n - b'0'),
                    more if more.iter().all(|&b| b == b'd') => level.max(0) + 1 + more.len() as i32,
                    _ => return Err(unknown(a)),
                };
            }
            _ if a.starts_with(b"-ly") => {
                ctx.log.target = Target::Syslog(facility(&a[3..])?);
            }
            _ if a.starts_with(b"-lm") => ctx.log.later = Some(facility(&a[3..])?),
            _ => {
                let n = if a.starts_with(b"-l") { 3 } else { 2 };
                let flag = a.get(..n).ok_or_else(|| unknown(a))?;
                if !matches!(
                    flag,
                    b"-b" | b"-t" | b"-T" | b"-r" | b"-R" | b"-lf" | b"-lp" | b"-L" | b"-W"
                ) {
                    return Err(unknown(a));
                }
                let value = if a.len() > n {
                    a[n..].to_vec()
                } else {
                    args.next()
                        .ok_or_else(|| {
                            fail(format!("option \"{}\" requires an argument", show(flag)))
                        })?
                        .into_vec()
                };
                let bad =
                    |what: &str| fail(format!("parseopts(): {what} of option \"{}\"", show(flag)));
                match flag {
                    b"-b" => {
                        ctx.block = integer(&value)
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or_else(|| bad("missing numerical value"))?;
                        if !(1..=16 * 1024 * 1024).contains(&ctx.block) {
                            return Err(fail("the block size is not from 1 to 16777216"));
                        }
                    }
                    b"-t" => {
                        s.grace = seconds(&value).ok_or_else(|| bad("invalid time"))?;
                    }
                    b"-T" => {
                        // A negative time is no limit.
                        s.idle = match value.strip_prefix(b"-") {
                            Some(rest) if seconds(rest).is_some() => None,
                            _ => Some(seconds(&value).ok_or_else(|| bad("invalid time"))?),
                        };
                    }
                    b"-r" => s.dumps[0] = Some(append(&value)?),
                    b"-R" => s.dumps[1] = Some(append(&value)?),
                    b"-lf" => ctx.log.target = Target::File(append(&value)?),
                    b"-lp" => ctx.log.name = value,
                    _ => lock = Some((value, flag == b"-W")),
                }
            }
        }
        ctx.log.threshold = match level {
            -1 => Error,
            0 | 1 => Warning,
            2 => Notice,
            3 => Info,
            _ => Debug,
        };
    }
    let [left, right] = &addresses[..] else {
        return Err(fail(format!(
            "exactly 2 addresses required (there are {}); use option \"-h\" for help",
            addresses.len()
        )));
    };
    if s.statistics {
        ctx.log.say(Warning, "statistics are experimental");
    }
    if let Some((file, wait)) = lock {
        ctx.lock(path(&file), wait)?;
    }
    let ways = [
        Use {
            reading: active[0],
            writing: active[1],
        },
        Use {
            reading: active[1],
            writing: active[0],
        },
    ];
    let left = address::open(ctx, left.as_bytes(), ways[0])?;
    if let Some(program) = address::replacement(right.as_bytes())? {
        return Err(program::replace_socat(ctx, &program, left));
    }
    let right = address::open(ctx, right.as_bytes(), ways[1])?;
    if descriptors || ctx.log.threshold <= Notice {
        let numbers = |end: &channel::End| {
            use std::os::fd::AsRawFd;
            let reader = end.reader.as_ref().map(|r| r.way.fd().as_raw_fd());
            let writer = end.writer.as_ref().and_then(|w| w.way.as_ref());
            let writer = writer.map(|w| w.fd().as_raw_fd());
            let (one, two) = (reader.or(writer), writer.or(reader));
            format!("[{},{}]", one.unwrap_or(-1), two.unwrap_or(-1))
        };
        let text = format!(
            "starting data transfer loop with FDs {} and {}",
            numbers(&left),
            numbers(&right)
        );
        if descriptors {
            ctx.log.always(Notice, text);
        } else {
            ctx.log.say(Notice, text);
        }
    }
    relay::transfer(ctx, &mut s, left, right)?;
    ctx.log.say(Notice, "exiting with status 0");
    Ok(())
}

fn host_name() -> Vec<u8> {
    // The node name, as uname -n shows it.
    bu_sys::system_fields().map_or_else(|_| Vec::new(), |fields| fields[1].as_bytes().to_vec())
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let mut ctx = Context::new();
    // A signal that stops socat also fails what it interrupts.
    let result = run(&mut ctx, argv).map_err(|e| {
        let stopped = (!e.text.is_empty()).then(|| ctx.check().err()).flatten();
        stopped.unwrap_or(e)
    });
    ctx.clean();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            if !failure.text.is_empty() {
                ctx.log.say(Error, &failure.text);
            }
            if failure.status != 0 {
                ctx.log.say(Notice, format!("exit({})", failure.status));
            }
            ExitCode::from(failure.status)
        }
    }
}
