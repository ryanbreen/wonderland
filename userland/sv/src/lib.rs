//! sv: ask runsv for a service's state, and tell it what to do. Written from
//! sv(8) and the capture image's runit, run as a black box.
#![forbid(unsafe_code)]
use bu_service::{
    number, reason,
    status::{State, Status},
    tai::Time,
};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant},
};

const USAGE: &str = "sv [-v] [-w sec] command service ...";
const HELP: &str = "Show or change the state of services that runsv runs.\n\
    \x20 status, up, down, once, exit          show, start, stop, start once, end runsv\n\
    \x20 pause, cont, hup, alarm, interrupt,\n\
    \x20 quit, 1, 2, term, kill                send the process this signal\n\
    \x20 start, stop, reload, restart,\n\
    \x20 try-restart, shutdown, check          the same, then wait and report\n\
    \x20 force-stop, force-reload,\n\
    \x20 force-restart, force-shutdown         kill the process when the wait runs out\n\
    \x20 -v      wait for up, down, term, once, cont, and exit too\n\
    \x20 -w SEC  wait this long (7)\n\
    A name that has no leading dot or slash and no trailing slash is in SVDIR (/etc/service).";
const TOO_MANY: u8 = 99;
const LOOK: Duration = Duration::from_millis(50);

fn open_pipe(path: PathBuf) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
        .open(path)
}

/// Whether runsv holds the directory. It keeps the reading end of
/// supervise/ok open, and without a reader the open fails with ENXIO.
pub fn running(dir: &Path) -> io::Result<bool> {
    match open_pipe(dir.join("supervise/ok")) {
        Ok(_) => Ok(true),
        // ENXIO is 6 on every Unix.
        Err(e) if e.raw_os_error() == Some(6) => Ok(false),
        Err(e) => Err(e),
    }
}

/// What chdir(2) would say about a service directory.
pub fn enter(dir: &Path) -> io::Result<()> {
    fs::metadata(dir.join(".")).map(drop)
}

/// Why a service has no state to show.
enum Missing {
    /// No runsv there.
    Gone,
    Trouble(&'static str, io::Error),
}

fn read_status(dir: &Path) -> Result<Status, Missing> {
    match running(dir) {
        Ok(true) => (),
        Ok(false) => return Err(Missing::Gone),
        Err(e) => return Err(Missing::Trouble("unable to open supervise/ok", e)),
    }
    let trouble = |e| Missing::Trouble("unable to read supervise/status", e);
    let bytes = fs::read(dir.join("supervise/status")).map_err(trouble)?;
    Status::unpack(&bytes).ok_or_else(|| trouble(io::Error::other("bad format")))
}

/// One state, such as `run: NAME: (pid 7) 3s, paused`.
fn describe(status: &Status, name: &[u8], dir: &Path, now: Time) -> Vec<u8> {
    let state = match status.state {
        State::Down => "down: ",
        State::Run => "run: ",
        State::Finish => "finish: ",
    };
    let mut line = [state.as_bytes(), name, b": "].concat();
    let mut add = |text: &str| line.extend_from_slice(text.as_bytes());
    let up = status.state != State::Down;
    if up {
        add(&format!("(pid {}) ", status.pid));
    }
    add(&format!(
        "{}s",
        now.seconds.saturating_sub(status.since.seconds)
    ));
    if status.paused {
        add(", paused");
    }
    let normally_down = dir.join("down").exists();
    match (up, normally_down) {
        (true, true) => add(", normally down"),
        (false, false) => add(", normally up"),
        _ => (),
    }
    match (up, status.want) {
        (true, b'd') => add(", want down"),
        (false, b'u') => add(", want up"),
        _ => (),
    }
    if status.term {
        add(", got TERM");
    }
    line
}

/// What a command waits for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// ./run is up, and ./check agrees.
    Up,
    Down,
    /// Started again since the command.
    Restart,
    Once,
    Continued,
    /// runsv ended.
    Gone,
    /// The state that was asked for last.
    Asked,
    /// Report at once.
    Nothing,
}

#[derive(Clone, Copy)]
struct Action {
    /// The characters for supervise/control.
    send: &'static [u8],
    wait: Wait,
    /// Wait and report even without -v.
    report: bool,
    kill: bool,
}

/// `None` is no command, and `Some(None)` is status.
fn action(word: &[u8]) -> Option<Option<Action>> {
    let plain = |send, wait| Action {
        send,
        wait,
        report: false,
        kill: false,
    };
    let waits = |send, wait| Action {
        report: true,
        ..plain(send, wait)
    };
    let kills = |send, wait| Action {
        kill: true,
        ..waits(send, wait)
    };
    // The whole word counts for these, and only the first letter after them.
    let full = match word {
        b"start" => waits(b"u", Wait::Up),
        b"stop" => waits(b"d", Wait::Down),
        b"reload" => waits(b"h", Wait::Nothing),
        b"restart" => waits(b"tcu", Wait::Restart),
        b"try-restart" => waits(b"tc", Wait::Restart),
        b"shutdown" => waits(b"x", Wait::Gone),
        b"check" => waits(b"", Wait::Asked),
        b"force-stop" => kills(b"d", Wait::Down),
        b"force-reload" => kills(b"tc", Wait::Restart),
        b"force-restart" => kills(b"tcu", Wait::Restart),
        b"force-shutdown" => kills(b"x", Wait::Gone),
        _ => match word.first()? {
            b's' => return Some(None),
            b'u' => plain(b"u", Wait::Up),
            b'd' => plain(b"d", Wait::Down),
            b'o' => plain(b"o", Wait::Once),
            b'e' => plain(b"x", Wait::Gone),
            b't' => plain(b"t", Wait::Restart),
            b'c' => plain(b"c", Wait::Continued),
            b'p' => plain(b"p", Wait::Nothing),
            b'h' => plain(b"h", Wait::Nothing),
            b'a' => plain(b"a", Wait::Nothing),
            b'i' => plain(b"i", Wait::Nothing),
            b'q' => plain(b"q", Wait::Nothing),
            b'1' => plain(b"1", Wait::Nothing),
            b'2' => plain(b"2", Wait::Nothing),
            b'k' => plain(b"k", Wait::Nothing),
            _ => return None,
        },
    };
    Some(Some(full))
}

struct Service<'a> {
    name: &'a [u8],
    dir: PathBuf,
    /// Nothing is left to send, to wait for, or to report.
    done: bool,
    /// Whether a process ran when the command was sent.
    was_up: bool,
}

/// ./check, when it exists, has the last word on whether a service is up.
fn available(dir: &Path) -> bool {
    if !dir.join("check").exists() {
        return true;
    }
    Command::new("./check")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn reached(service: &Service, wait: Wait, status: &Status, begun: Time) -> bool {
    let up = status.state == State::Run;
    let down = status.state == State::Down;
    let new = status.since >= begun;
    match wait {
        Wait::Nothing => true,
        Wait::Up => up && available(&service.dir),
        Wait::Down => down,
        Wait::Gone => false,
        Wait::Continued => !status.paused,
        Wait::Once => up || new,
        Wait::Restart if status.want == b'd' => down,
        // Nothing restarts what wasn't running, unless up was sent too.
        Wait::Restart if !service.was_up && down && status.want != b'u' => true,
        Wait::Restart => up && new && available(&service.dir),
        // A service that runs once also wants down. TERM tells them apart.
        Wait::Asked if status.want == b'd' => down || (up && !status.term),
        Wait::Asked => up && available(&service.dir),
    }
}

/// Where output goes, and how many services had trouble.
struct Report {
    failures: u8,
}

impl Report {
    fn line(&self, parts: &[&[u8]]) {
        let mut line = parts.concat();
        line.push(b'\n');
        let _ = io::stdout().write_all(&line);
    }
    fn fail(&mut self, parts: &[&[u8]]) {
        self.line(parts);
        self.failures = self.failures.saturating_add(1).min(TOO_MANY);
    }
    fn missing(&mut self, name: &[u8], missing: &Missing) {
        match missing {
            Missing::Gone => self.fail(&[b"fail: ", name, b": runsv not running"]),
            Missing::Trouble(what, e) => {
                let why = reason(e);
                self.fail(&[
                    b"warning: ",
                    name,
                    b": ",
                    what.as_bytes(),
                    b": ",
                    why.as_bytes(),
                ]);
            }
        }
    }
}

/// Show one service and its log service. The result is true when it's up.
fn show(service: &Service, report: &mut Report) -> Option<bool> {
    let now = Time::now();
    let status = match read_status(&service.dir) {
        Ok(status) => status,
        Err(missing) => {
            report.missing(service.name, &missing);
            return None;
        }
    };
    let mut line = describe(&status, service.name, &service.dir, now);
    let log = service.dir.join("log");
    if log.is_dir() {
        line.extend_from_slice(b"; ");
        line.extend(match read_status(&log) {
            Ok(status) => describe(&status, b"log", &log, now),
            Err(Missing::Gone) => b"fail: log: runsv not running".to_vec(),
            Err(Missing::Trouble(what, e)) => {
                format!("warning: log: {what}: {}", reason(&e)).into_bytes()
            }
        });
    }
    report.line(&[&line]);
    Some(status.state != State::Down)
}

fn send(dir: &Path, bytes: &[u8]) -> io::Result<()> {
    open_pipe(dir.join("supervise/control"))?.write_all(bytes)
}

/// Send the command to every service, then wait for all of them together.
fn control(services: &mut [Service], action: Action, wait: Option<Duration>, report: &mut Report) {
    let begun = Time::now();
    for service in services.iter_mut().filter(|s| !s.done) {
        match read_status(&service.dir) {
            Ok(status) => service.was_up = status.state != State::Down,
            Err(Missing::Gone) if action.wait == Wait::Gone => {
                report.line(&[b"ok: ", service.name, b": runsv not running"]);
                service.done = true;
                continue;
            }
            Err(missing) => {
                report.missing(service.name, &missing);
                service.done = true;
                continue;
            }
        }
        if let Err(e) = send(&service.dir, action.send) {
            let missing = Missing::Trouble("unable to write to supervise/control", e);
            report.missing(service.name, &missing);
            service.done = true;
        }
    }
    let Some(limit) = wait else {
        return;
    };
    let until = Instant::now() + limit;
    loop {
        let late = Instant::now() >= until;
        for service in services.iter_mut().filter(|s| !s.done) {
            let status = match read_status(&service.dir) {
                Ok(status) => status,
                Err(Missing::Gone) if action.wait == Wait::Gone => {
                    report.line(&[b"ok: ", service.name, b": runsv not running"]);
                    service.done = true;
                    continue;
                }
                Err(missing) => {
                    report.missing(service.name, &missing);
                    service.done = true;
                    continue;
                }
            };
            let shown = || describe(&status, service.name, &service.dir, Time::now());
            if reached(service, action.wait, &status, begun) {
                report.line(&[b"ok: ", &shown()]);
            } else if late && action.kill {
                report.fail(&[b"kill: ", &shown()]);
                let _ = send(&service.dir, b"k");
            } else if late {
                report.fail(&[b"timeout: ", &shown()]);
            } else {
                continue;
            }
            service.done = true;
        }
        if services.iter().all(|s| s.done) {
            return;
        }
        std::thread::sleep(LOOK);
    }
}

fn directory(name: &OsStr) -> PathBuf {
    let bytes = name.as_bytes();
    if bytes.starts_with(b".") || bytes.starts_with(b"/") || bytes.ends_with(b"/") {
        return name.into();
    }
    let base = std::env::var_os("SVDIR").unwrap_or_else(|| "/etc/service".into());
    Path::new(&base).join(name)
}

pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let argv0 = argv.next().unwrap_or_else(|| "sv".into());
    let base = Path::new(&argv0).file_name().unwrap_or(OsStr::new("sv"));
    // A link with another name is that service's init script.
    let script = (base != "sv").then_some(base);
    let (usage, wrong_use) = match script {
        Some(name) => (format!("{} [-w sec] command", name.display()), 2),
        None => (USAGE.into(), 100),
    };
    let args: Vec<_> = argv.collect();
    let parsed = match bu_service::options(&args, b"v", b"w") {
        Ok(parsed) => parsed,
        Err(stop) => {
            let version = env!("CARGO_PKG_VERSION");
            return bu_service::stop("sv", version, &usage, HELP, stop, wrong_use);
        }
    };
    let mut verbose = false;
    let mut limit = std::env::var_os("SVWAIT").and_then(|text| number(&text));
    for (option, value) in parsed.given {
        verbose = true;
        if option == b'w' {
            limit = number(value.unwrap_or_default());
            if limit.is_none() {
                return bu_service::wrong_use(&usage, wrong_use);
            }
        }
    }
    let limit = Duration::from_secs(limit.unwrap_or(7));
    let names: Vec<&OsStr> = match script {
        Some(name) => vec![name],
        None => parsed
            .operands
            .iter()
            .skip(1)
            .map(|s| s.as_os_str())
            .collect(),
    };
    let command = parsed
        .operands
        .first()
        .and_then(|word| action(word.as_bytes()));
    let (Some(command), false) = (command, names.is_empty()) else {
        return bu_service::wrong_use(&usage, wrong_use);
    };
    let mut report = Report { failures: 0 };
    let mut services: Vec<Service> = names
        .into_iter()
        .map(|name| Service {
            name: name.as_bytes(),
            dir: directory(name),
            done: false,
            was_up: false,
        })
        .collect();
    let mut up = None;
    for service in &mut services {
        if let Err(e) = enter(&service.dir) {
            let why = reason(&e);
            report.fail(&[
                b"fail: ",
                service.name,
                b": unable to change to service directory: ",
                why.as_bytes(),
            ]);
            service.done = true;
        } else if command.is_none() {
            up = show(service, &mut report);
        }
    }
    if let Some(action) = command {
        let wait = (verbose || action.report).then_some(limit);
        control(&mut services, action, wait, &mut report);
    }
    match script {
        None => report.failures,
        Some(_) if command.is_some() => report.failures.min(1),
        // The states that an init script's status distinguishes.
        Some(_) => match up {
            Some(true) => 0,
            Some(false) => 3,
            None => 4,
        },
    }
    .into()
}
