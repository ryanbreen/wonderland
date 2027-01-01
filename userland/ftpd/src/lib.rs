//! ftpd(8) of GNU inetutils, without its code. The server is installed without
//! a listener.
#![forbid(unsafe_code)]

mod commands;
mod control;
mod listing;
mod login;
mod names;
mod session;
#[cfg(test)]
mod tests;
mod transfer;

use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

const HELP: &str = "Usage: ftpd [OPTION...]
Serve one FTP connection from standard input, or all of them with -D.
FTP sends passwords in clear text.
  -4, --ipv4                 with -D, listen on IPv4 only
  -6, --ipv6                 with -D, listen on IPv6 only
  -a, --auth=default         check passwords in the account files
  -A, --anonymous-only       serve the anonymous account alone
  -d, --debug                log each command and reply
  -D, --daemon               serve on the ftp port without inetd
  -l, --logging              log each session, and twice each file too
      --non-rfc2577          tell a client which accounts can log in
  -p, --pidfile[=FILE]       with -D, write the process ID to FILE
  -q, --no-version           do not tell a client the version
  -t, --timeout=SECONDS      end a session after this silence (900)
  -T, --max-timeout=SECONDS  the longest silence a client can ask for (7200)
  -u, --umask=MODE           the file mode creation mask (027)
  -?, --help                 display this help
      --usage                display a short usage message
  -V, --version              display the version
";
const USAGE: &str = "Usage: ftpd [-46AdDlqV?] [-a default] [-p[FILE]] [-t SECONDS] [-T SECONDS] \
                     [-u MODE] [--non-rfc2577]\n";
const SPECS: &[Spec] = &[
    Spec::new("ipv4", Some('4'), Arg::Flag),
    Spec::new("ipv6", Some('6'), Arg::Flag),
    Spec::new("auth", Some('a'), Arg::Required),
    Spec::new("anonymous-only", Some('A'), Arg::Flag),
    Spec::new("debug", Some('d'), Arg::Flag),
    Spec::new("daemon", Some('D'), Arg::Flag),
    Spec::new("logging", Some('l'), Arg::Flag),
    Spec::new("non-rfc2577", None, Arg::Flag),
    Spec::new("pidfile", Some('p'), Arg::Optional),
    Spec::new("no-version", Some('q'), Arg::Flag),
    Spec::new("timeout", Some('t'), Arg::Required),
    Spec::new("max-timeout", Some('T'), Arg::Required),
    Spec::new("umask", Some('u'), Arg::Required),
    Spec::new("help", Some('?'), Arg::Flag),
    Spec::new("usage", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// The status of a command line that is wrong (sysexits(3)).
const WRONG: u8 = 64;

#[derive(Clone)]
struct Options {
    daemon: bool,
    anonymous_only: bool,
    logging: usize,
    debug: bool,
    quiet: bool,
    tell: bool,
    /// With -D, listen on IPv6 alone, or on IPv4 alone.
    family: Option<bool>,
    pidfile: Option<PathBuf>,
    /// The silence that ends a session, and the longest that a client can ask for. Zero
    /// stands for no end.
    idle: Duration,
    longest: Duration,
    umask: u32,
}
impl Default for Options {
    fn default() -> Self {
        let run = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
            "/var/run/ftpd.pid"
        } else {
            "/run/ftpd.pid"
        };
        Self {
            daemon: false,
            anonymous_only: false,
            logging: 0,
            debug: false,
            quiet: false,
            tell: false,
            family: None,
            pidfile: Some(run.into()),
            idle: Duration::from_secs(900),
            longest: Duration::from_secs(7200),
            umask: 0o027,
        }
    }
}

/// The log of the system and the time zone for its lines, both reached before the session leaves for another root.
#[cfg(not(target_os = "macos"))]
struct Log(Option<std::os::unix::net::UnixDatagram>, bu_time::Zone);
#[cfg(target_os = "macos")]
struct Log();
impl Log {
    #[cfg(target_os = "macos")]
    fn open() -> Self {
        Self()
    }
    #[cfg(not(target_os = "macos"))]
    fn open() -> Self {
        let socket = std::os::unix::net::UnixDatagram::unbound();
        Self(
            socket
                .ok()
                .filter(|socket| socket.connect(bu_syslog::SOCKET).is_ok()),
            bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
                .unwrap_or_else(|_| bu_time::Zone::utc()),
        )
    }
    #[cfg(not(target_os = "macos"))]
    fn stamp(&self) -> Option<String> {
        let now = std::time::UNIX_EPOCH.elapsed().ok()?;
        let now = bu_time::Timestamp::new(now.as_secs() as i64, 0).ok()?;
        self.1.format(now, "%b %e %T").ok()
    }
    /// Log a message of the facility LOG_FTP. A log that is not there stops no session.
    fn send(&self, level: u8, body: &[u8]) {
        const LOG_FTP: u8 = 11 << 3;
        let tag = format!("ftpd[{}]", std::process::id());
        #[cfg(target_os = "macos")]
        let _ = bu_syslog::local(LOG_FTP | level, tag.as_bytes(), body);
        #[cfg(not(target_os = "macos"))]
        if let (Some(socket), Some(stamp)) = (&self.0, self.stamp()) {
            let message = bu_syslog::Message {
                pri: LOG_FTP | level,
                host: b"",
                stamp: stamp.as_bytes(),
                tag: tag.as_bytes(),
                pid: b"",
                modern: false,
            };
            let _ = socket.send(&message.encode(body));
        }
    }
    fn error(&self, body: &[u8]) {
        self.send(3, body);
    }
    fn notice(&self, body: &[u8]) {
        self.send(5, body);
    }
    fn info(&self, body: &[u8]) {
        self.send(6, body);
    }
    fn debug(&self, body: &[u8]) {
        self.send(7, body);
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics("ftpd");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(SPECS, &args) {
        Ok(p) => p,
        Err(error) => return wrong(&error),
    };
    let mut opts = Options::default();
    let mut capped = false;
    let number = |value: &OsStr| session::decimal::<u32>(value.as_bytes());
    for option in parsed.options {
        let value = option.value.unwrap_or_default();
        let fits = match option.name {
            "daemon" => {
                opts.daemon = true;
                true
            }
            "anonymous-only" => {
                opts.anonymous_only = true;
                true
            }
            "logging" => {
                opts.logging += 1;
                true
            }
            "debug" => {
                opts.debug = true;
                true
            }
            "no-version" => {
                opts.quiet = true;
                true
            }
            "non-rfc2577" => {
                opts.tell = true;
                true
            }
            family @ ("ipv4" | "ipv6") => {
                // Both together are what is served without either.
                let six = family == "ipv6";
                opts.family = opts.family.is_none_or(|other| other == six).then_some(six);
                true
            }
            "pidfile" => {
                opts.pidfile = option.value.filter(|v| !v.is_empty()).map(PathBuf::from);
                true
            }
            "auth" if value == "pam" => {
                return wrong(OsStr::new(
                    "-a pam is not supported: passwords are checked in the account files",
                ))
            }
            "auth" => value == "default",
            "timeout" => number(value).is_some_and(|n| {
                opts.idle = Duration::from_secs(n.into());
                true
            }),
            "max-timeout" => number(value).is_some_and(|n| {
                opts.longest = Duration::from_secs(n.into());
                capped = true;
                true
            }),
            "umask" => value
                .to_str()
                .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|v| u32::from_str_radix(v, 8).ok())
                .filter(|mask| *mask <= 0o777)
                .is_some_and(|mask| {
                    opts.umask = mask;
                    true
                }),
            "help" => return diag.report_help(HELP, 0),
            "usage" => return diag.report_help(USAGE, 0),
            "version" => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
            _ => unreachable!(),
        };
        if !fits {
            let letter = match option.name {
                "auth" => 'a',
                "timeout" => 't',
                "max-timeout" => 'T',
                _ => 'u',
            };
            return wrong(OsStr::new(&format!("bad value for -{letter}")));
        }
    }
    if !parsed.operands.is_empty() {
        wrong(OsStr::new("surplus arguments"));
        return 1.into();
    }
    // A limit that was given holds for the time at the start too.
    if capped {
        opts.idle = opts.idle.min(opts.longest);
    } else {
        opts.longest = opts.longest.max(opts.idle);
    }
    match login::run(opts) {
        Ok(status) => status.into(),
        Err(e) => diag.finish(Err(e), 1),
    }
}

fn wrong(error: &OsStr) -> ExitCode {
    let _ = io::stderr().write_all(
        &[
            b"ftpd: ".as_slice(),
            error.as_bytes(),
            b"\nTry 'ftpd --help' or 'ftpd --usage' for more information.\n",
        ]
        .concat(),
    );
    WRONG.into()
}
