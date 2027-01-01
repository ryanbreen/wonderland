//! The Network Time Protocol daemon (RFC 5905): it follows time servers,
//! keeps the clock, gives the time to others, and answers ntpq (RFC 9327).
#![forbid(unsafe_code)]

mod access;
mod account;
mod clock;
mod clocks;
mod config;
mod control;
mod daemon;
mod discipline;
mod ke;
mod keys;
mod leap;
mod log;
mod net;
mod nts;
mod packet;
mod peer;
mod rtc;
mod stamp;
mod stats;
mod system;
#[cfg(test)]
mod tests;

use bu_opt::{Arg, Spec};
use config::{Command as Line, Listen, Source};
use daemon::Daemon;
use log::Log;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::fd::AsFd,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::{ExitCode, Stdio},
    time::{Duration, Instant},
};

const HELP: &str = "Usage: ntpd [OPTION]... [SERVER]...
Keep the system clock right with NTP servers, and give the time to others.

  -4, --ipv4                 use IPv4 alone
  -6, --ipv6                 use IPv6 alone
  -c, --configfile=FILE      read FILE instead of /etc/ntpsec/ntp.conf
  -d, --debug-level          show more of what happens; can be repeated
  -D, --set-debug-level=N    show as much as with -d N times
  -f, --driftfile=FILE       keep the frequency of the clock in FILE
  -g, --panicgate            let the first correction be over 1000 seconds
  -G                         make the first correction a step
  -i, --jaildir=DIR          make DIR the root directory
  -I, --interface=IFACE      listen on this interface or address alone, and on
                             localhost; can be repeated
  -k, --keyfile=FILE         read symmetric keys from FILE
  -l, --logfile=FILE         write messages to FILE and not to the system log
  -L, --novirtualips         leave out interfaces with a colon in their names
  -m, --mdns                 no effect, as in Debian
  -n, --nofork               stay in the foreground
  -N, --nice                 run at the highest priority
  -p, --pidfile=FILE         write the process ID to FILE
  -P, --priority=N           run at this real-time priority
  -q, --quit                 set the clock once and exit
  -s, --statsdir=DIR         write statistics files to DIR
  -t, --trustedkey=KEY       trust this key; can be repeated
  -u, --user=USER[:GROUP]    run as this user, who can still set the clock
  -U, --updateinterval=SEC   no effect: new addresses are found in 5 seconds
  -w, --wait-sync=SEC        exit once a server is followed, or fail after SEC
  -x, --slew                 step only if the clock is over 600 seconds off
  -z, --var=NAME=VALUE       add a variable for ntpq
  -Z, --dvar=NAME=VALUE      the same, and list it with the others
  -h, --help                 show this help
  -V, --version              show the version

Each SERVER is asked as with a server line of the file and iburst.";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args = argv.skip(1).collect::<Vec<_>>();
    let table = [
        Spec::new("ipv4", Some('4'), Arg::Flag),
        Spec::new("ipv6", Some('6'), Arg::Flag),
        Spec::new("assert", Some('a'), Arg::Flag),
        Spec::new("configfile", Some('c'), Arg::Required),
        Spec::new("debug-level", Some('d'), Arg::Flag),
        Spec::new("set-debug-level", Some('D'), Arg::Required),
        Spec::new("driftfile", Some('f'), Arg::Required),
        Spec::new("panicgate", Some('g'), Arg::Flag),
        Spec::new("", Some('G'), Arg::Flag),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("jaildir", Some('i'), Arg::Required),
        Spec::new("interface", Some('I'), Arg::Required),
        Spec::new("keyfile", Some('k'), Arg::Required),
        Spec::new("logfile", Some('l'), Arg::Required),
        Spec::new("novirtualips", Some('L'), Arg::Flag),
        Spec::new("mdns", Some('m'), Arg::Flag),
        Spec::new("nofork", Some('n'), Arg::Flag),
        Spec::new("nice", Some('N'), Arg::Flag),
        Spec::new("pidfile", Some('p'), Arg::Required),
        Spec::new("priority", Some('P'), Arg::Required),
        Spec::new("quit", Some('q'), Arg::Flag),
        Spec::new("statsdir", Some('s'), Arg::Required),
        Spec::new("trustedkey", Some('t'), Arg::Required),
        Spec::new("user", Some('u'), Arg::Required),
        Spec::new("updateinterval", Some('U'), Arg::Required),
        Spec::new("version", Some('V'), Arg::Flag),
        Spec::new("wait-sync", Some('w'), Arg::Required),
        Spec::new("slew", Some('x'), Arg::Flag),
        Spec::new("var", Some('z'), Arg::Required),
        Spec::new("dvar", Some('Z'), Arg::Required),
    ];
    let options = match bu_opt::getopt_native(&table, &args) {
        Ok(options) => options,
        Err(message) => {
            let line = [b"ntpd: ", message.as_encoded_bytes(), b"\n"].concat();
            let _ = io::stderr().write_all(&line);
            return ExitCode::FAILURE;
        }
    };
    let choices = match Choices::read(&options) {
        Ok(Some(choices)) => choices,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => return bu_sys::finish("ntpd", Err(e)),
    };
    // A service outlives whoever reads its messages.
    let _ = bu_sys::ignore_sigpipe();
    let child = std::env::var_os(CHILD).is_some();
    if choices.quit || choices.foreground || child {
        return run(choices, &args, child);
    }
    detach(&choices, &args).unwrap_or_else(|e| bu_sys::finish("ntpd", Err(e)))
}

/// What the command line asks for.
#[derive(Default)]
struct Choices {
    file: PathBuf,
    /// -c named that file.
    named: bool,
    only: Option<bool>,
    debug: u32,
    gate: bool,
    leap: bool,
    slew: bool,
    jail: Option<OsString>,
    interfaces: Vec<(Listen, config::Interfaces)>,
    plain: bool,
    foreground: bool,
    hurry: Option<Option<i32>>,
    quit: bool,
    user: Option<OsString>,
    wait: Option<u64>,
    /// Options that say the same as a line of the file. The file comes after
    /// them, so its lines win.
    lines: Vec<Line>,
}

impl Choices {
    /// None is the answer to an option that shows something and ends.
    fn read(options: &bu_opt::Parsed<'_>) -> io::Result<Option<Self>> {
        let bad = |name: &str, value: &OsStr| {
            io::Error::other(format!("invalid argument {} for --{name}", bu_quote::locale(value)))
        };
        let mut found = Self::default();
        let mut file = None;
        for option in &options.options {
            let value = option.value.unwrap_or_default();
            let path = || PathBuf::from(value);
            let number = |most: u32| {
                let number = value.to_str().and_then(|v| v.parse::<u32>().ok());
                number.filter(|n| *n <= most).ok_or_else(|| bad(option.name, value))
            };
            match option.name {
                "ipv4" => found.only = Some(true),
                "ipv6" => found.only = Some(false),
                "assert" => return Err(io::Error::other("--assert is not supported")),
                "configfile" => file = Some(value),
                "debug-level" => found.debug += 1,
                "set-debug-level" => found.debug = number(100)?,
                "driftfile" => found.lines.push(Line::Drift(Some(path()))),
                "panicgate" => found.gate = true,
                "" => found.leap = true,
                "help" => return writeln!(bu_sys::stdout(), "{HELP}").map(|()| None),
                "version" => {
                    return bu_diag::print_version("ntpd", env!("CARGO_PKG_VERSION")).map(|()| None)
                }
                "jaildir" => found.jail = Some(value.into()),
                "interface" => {
                    let which = config::interfaces(value.as_bytes());
                    let which = which.ok_or_else(|| bad(option.name, value))?;
                    found.interfaces.push((Listen::Listen, which));
                }
                "keyfile" => found.lines.push(Line::Keys(path())),
                "logfile" => found.lines.push(Line::Log(path())),
                "novirtualips" => found.plain = true,
                // Debian's ntpd is built without what this needs, and does
                // nothing either.
                "mdns" => {}
                "nofork" => found.foreground = true,
                "nice" => found.hurry = Some(None),
                "pidfile" => found.lines.push(Line::Pid(path())),
                "priority" => found.hurry = Some(Some(number(99)? as i32)),
                "quit" => found.quit = true,
                "statsdir" => {
                    // The name is that of a directory, with or without a
                    // slash at its end.
                    let mut directory = value.to_owned();
                    if !value.as_bytes().ends_with(b"/") {
                        directory.push("/");
                    }
                    found.lines.push(Line::StatsDir(directory));
                }
                "trustedkey" => {
                    let key = number(65535)? as u16;
                    if key == 0 {
                        return Err(bad(option.name, value));
                    }
                    found.lines.push(Line::Trust(key, key));
                }
                "user" => found.user = Some(value.into()),
                // New addresses are found sooner than any interval that this
                // can ask for, as they are where the kernel tells of them.
                "updateinterval" => {
                    number(u32::MAX)?;
                }
                "wait-sync" => found.wait = Some(number(i32::MAX as u32)?.into()),
                "slew" => found.slew = true,
                "var" | "dvar" => {
                    let pair = value.to_str().and_then(config::variable);
                    let (name, text) = pair.ok_or_else(|| bad(option.name, value))?;
                    found.lines.push(Line::Variable(name, text, option.name == "dvar"));
                }
                _ => unreachable!(),
            }
        }
        if !account::CONFINES && (found.user.is_some() || found.jail.is_some()) {
            return Err(io::Error::other(
                "--user and --jaildir are not supported here: only the superuser can set the clock of this system",
            ));
        }
        if found.wait.is_some() && (found.quit || found.foreground) {
            return Err(io::Error::other("--wait-sync cannot be used with --nofork or --quit"));
        }
        for host in &options.operands {
            let source = Source {
                iburst: true,
                v4: found.only,
                ..Source::new(host.as_bytes(), false)
            };
            found.lines.push(Line::Source(source));
        }
        found.named = file.is_some();
        found.file = file.unwrap_or_else(|| default_file(present)).into();
        Ok(Some(found))
    }
}

/// Debian's configuration file, and then the one ntpd names elsewhere.
const FILES: [&str; 2] = ["/etc/ntpsec/ntp.conf", "/etc/ntp.conf"];

fn default_file(exists: impl Fn(&str) -> bool) -> &'static OsStr {
    let found = FILES.into_iter().find(|file| exists(file));
    OsStr::new(found.unwrap_or(FILES[0]))
}

/// Whether a file is there, or could be: one that ntpd may not look at is an
/// error when it is read, and no reason to take the next one.
fn present(file: &str) -> bool {
    use io::ErrorKind::{NotADirectory, NotFound};
    match std::fs::symlink_metadata(file) {
        Ok(_) => true,
        Err(e) => !matches!(e.kind(), NotFound | NotADirectory),
    }
}

fn run(choices: Choices, args: &[OsString], child: bool) -> ExitCode {
    let mut log = Log::new(!child, choices.debug);
    // Errors go where the messages go, and to whoever started the command
    // when that is not here.
    let result = Daemon::new(clock::Kernel::default(), Log::new(!child, choices.debug));
    let mut daemon = match result {
        Ok(daemon) => daemon,
        Err(e) => {
            log.error(&bu_diag::file_error(&e));
            return ExitCode::FAILURE;
        }
    };
    let done = prepare(&mut daemon, choices, args, child).and_then(|()| daemon.run());
    let Err(e) = done else { return ExitCode::SUCCESS };
    daemon.log.error(&format!("{}; EXITING", bu_diag::file_error(&e)));
    match daemon.log.foreground && daemon.log.is_file() {
        true => bu_sys::finish("ntpd", Err(e)),
        false => ExitCode::FAILURE,
    }
}

fn prepare(
    daemon: &mut Daemon<clock::Kernel>,
    choices: Choices,
    args: &[OsString],
    child: bool,
) -> io::Result<()> {
    let args: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
    let started = [
        format!("ntpd (Wonderland) {}: Starting", env!("CARGO_PKG_VERSION")),
        format!("Command line: ntpd {}", args.join(" ")),
    ];
    for line in &started {
        daemon.log.say("INIT", line);
    }
    let account = choices.user.as_deref().map(account::find).transpose()?;
    daemon.log.guard = account.as_ref().map(account::Account::ids);
    daemon.stats.held = account.as_ref().map(|_| Vec::new());
    daemon.quit = choices.quit;
    daemon.control.gate = choices.gate;
    daemon.control.leap = choices.leap;
    daemon.net.only = choices.only;
    daemon.net.plain = choices.plain;
    daemon.interfaces_set = choices.plain || !choices.interfaces.is_empty();
    daemon.net.rules = choices.interfaces;
    if let Some(priority) = choices.hurry {
        if let Err(e) = account::hurry(priority) {
            daemon.log.error(&format!("cannot run at that priority: {}", bu_diag::file_error(&e)));
        }
    }
    // The messages go to the file of -l from the start.
    let (logs, given): (Vec<_>, Vec<_>) =
        choices.lines.into_iter().partition(|l| matches!(l, Line::Log(_)));
    for line in logs {
        // A log file starts with what has been said so far.
        if let Err(why) = daemon.apply(line) {
            daemon.log.say("CONFIG", &why);
        }
        started.iter().for_each(|line| daemon.log.say("INIT", line));
    }
    let name = bu_quote::locale(choices.file.as_os_str());
    daemon.log.say("CONFIG", &format!("reading {name}"));
    let log = &mut daemon.log;
    let lines = config::load(&choices.file, choices.named, &mut |text| log.say("CONFIG", &text))?;
    if choices.slew {
        // The file can still choose others.
        (daemon.control.limits.step_forward, daemon.control.limits.step_back) = (600.0, 600.0);
    }
    let lost = lines.iter().find_map(|line| match line {
        Line::Lost(place) => Some(place.clone()),
        _ => None,
    });
    // The servers come last, when the keys and the rules for them are known,
    // and then the unpeer lines, wherever in the file they are.
    let all = given.into_iter().chain(lines);
    let (sources, others): (Vec<_>, Vec<_>) = all.partition(|l| matches!(l, Line::Source(_)));
    let (removed, others): (Vec<_>, Vec<_>) =
        others.into_iter().partition(|l| matches!(l, Line::Unpeer(_)));
    for line in others {
        let moved = matches!(line, Line::Log(_));
        if let Err(why) = daemon.apply(line) {
            daemon.log.say("CONFIG", &why);
        }
        if moved {
            started.iter().for_each(|line| daemon.log.say("INIT", line));
        }
    }
    // A line that was skipped may have asked for a source, and not for DHCP.
    daemon.dhcp = sources.is_empty() && lost.is_none();
    if let Some(place) = lost.filter(|_| sources.is_empty()) {
        let text = format!("{place} was skipped, so no servers from DHCP are taken");
        daemon.log.say("CONFIG", &text);
    }
    for line in sources.into_iter().chain(removed) {
        if let Err(why) = daemon.apply(line) {
            daemon.log.say("CONFIG", &why);
        }
    }
    daemon.start()?;
    account::confine(choices.jail.as_deref(), account.as_ref())?;
    daemon.settle();
    daemon.give_keys()?;
    if child {
        daemon.synchronized = Some(Box::new(|| {
            // -w: the command that waits reads this.
            let _ = io::stdout().write_all(b"\n").and_then(|()| io::stdout().flush());
        }));
    }
    Ok(())
}

/// Set for the process that is the daemon, so that it knows that nobody
/// reads its messages.
const CHILD: &str = "WONDERLAND_NTPD_CHILD";

/// Start the daemon as a session of its own. With -w, wait until its clock is
/// right.
fn detach(choices: &Choices, args: &[OsString]) -> io::Result<ExitCode> {
    // Say here what is wrong with the user and the file, while someone can
    // read it.
    choices.user.as_deref().map(account::find).transpose()?;
    config::load(&choices.file, choices.named, &mut |text| {
        let _ = writeln!(io::stderr(), "ntpd: {text}");
    })?;
    let mut child = bu_sys::again("ntpd")?;
    let output = if choices.wait.is_some() { Stdio::piped() } else { Stdio::null() };
    child.args(args).env(CHILD, "1");
    child.stdin(Stdio::null()).stdout(output).stderr(Stdio::null());
    bu_sys::launch::new_session(&mut child, false);
    let mut child = child.spawn()?;
    let (Some(seconds), Some(mut output)) = (choices.wait, child.stdout.take()) else {
        return Ok(ExitCode::SUCCESS);
    };
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match bu_sys::screen::poll_input(Some(output.as_fd()), left) {
            Ok(true) => break,
            Ok(false) if left.is_zero() => {
                writeln!(io::stderr(), "ntpd: -w/--wait-sync {seconds} timed out.")?;
                // ETIMEDOUT, as the manual page has it.
                let status = if cfg!(any(target_os = "linux", target_os = "breenix")) { 110 } else { 60 };
                return Ok(ExitCode::from(status));
            }
            Ok(false) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    match output.read(&mut [0])? {
        0 => Err(io::Error::other("the daemon ended. The system log says why")),
        _ => Ok(ExitCode::SUCCESS),
    }
}
