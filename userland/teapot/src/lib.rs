//! teapot, an HTTP server that is compatible with nginx: its command line. See the manual page teapot(8).
#![forbid(unsafe_code)]
mod access;
mod body;
mod browser;
mod bytes;
mod cache;
mod caching;
mod callers;
mod cgi;
mod channel;
mod charset;
mod client;
mod commands;
mod conf;
mod conn;
mod content;
mod dav;
mod directives;
mod door;
mod fastcgi;
mod geo;
mod grpc;
mod hello;
mod inner;
mod lex;
mod limits;
mod links;
mod listen;
mod log;
mod mailing;
mod master;
mod memcached;
mod mp4;
mod names;
mod opened;
mod outward;
mod owned;
mod pages;
mod pictures;
mod proxied;
mod proxy;
mod quic;
mod read;
mod reads;
mod recent;
mod referer;
mod relay;
mod reply;
mod request;
mod resolver;
mod room;
mod saving;
mod serve;
mod session;
mod sessions;
mod signals;
mod slice;
mod split;
mod spool;
mod ssi;
mod status;
mod styles;
mod sub;
mod syslog;
mod tally;
mod tls;
mod units;
mod upstream;
mod userid;
mod value;
mod vars;
mod whole;
mod worker;

use conf::Level;
use log::{failure, report, Clock, Files, LogFile, STDERR};
use read::{Fault, Ways};
use std::{
    cell::{Cell, RefCell},
    ffi::{OsStr, OsString},
    io::Write,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
    process::ExitCode,
    sync::OnceLock,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const NAME: &str = "teapot";
/// What the server calls itself.
pub const SERVER: &str = concat!("teapot/", env!("CARGO_PKG_VERSION"), " (Wonderland)");
/// The original, whose name a link to this program can have, and the version whose behavior this follows.
const ORIGINAL: &str = "nginx";
const COMPATIBLE: &str = "nginx/1.26.3";
/// Scripts look for the original's name at the start of a message, so there it is the name that
/// this program was called by.
static CALLED: OnceLock<&str> = OnceLock::new();
pub fn called() -> &'static str {
    CALLED.get_or_init(|| NAME)
}
/// The paths that Debian's package has.
const PREFIX: &str = "/usr/share/nginx/";
const CONFIGURATION: &str = "/etc/nginx/nginx.conf";
pub const ACCESS_LOG: &str = "/var/log/nginx/access.log";
pub const PID: &str = "/run/nginx.pid";
/// Where parts of the bodies of requests go, and of the answers of other servers.
pub const BODIES: &str = "/var/lib/nginx/body";
pub const ANSWERS: &str = "/var/lib/nginx/proxy";
pub const FASTCGI: &str = "/var/lib/nginx/fastcgi";
pub const UWSGI: &str = "/var/lib/nginx/uwsgi";
pub const SCGI: &str = "/var/lib/nginx/scgi";

fn usage() -> String {
    let name = called();
    let blank = " ".repeat(name.len());
    format!(
        "\
Usage: {name} [-?hvVtTq] [-s signal] [-p prefix]
       {blank} [-e filename] [-c filename] [-g directives]
{OPTIONS}"
    )
}
const OPTIONS: &str = "
Options:
  -?,-h         : this help
  -v            : show version and exit
  -V            : show version and configure options then exit
  -t            : test configuration and exit
  -T            : test configuration, dump it and exit
  -q            : suppress non-error messages during configuration testing
  -s signal     : send signal to a master process: stop, quit, reopen, reload
  -p prefix     : set prefix path (default: /usr/share/nginx/)
  -e filename   : set error log file (default: stderr)
  -c filename   : set configuration file (default: /etc/nginx/nginx.conf)
  -g directives : set global directives out of configuration file

";

/// What the command line asks for.
#[derive(Default, Debug, PartialEq)]
struct Asked {
    help: bool,
    version: bool,
    options: bool,
    test: bool,
    dump: bool,
    quiet: bool,
    signal: Option<i32>,
    prefix: Option<Vec<u8>>,
    error_log: Option<Vec<u8>>,
    configuration: Option<Vec<u8>>,
    directives: Vec<u8>,
}

fn options(args: impl Iterator<Item = OsString>) -> Result<Asked, String> {
    let mut asked = Asked::default();
    let mut args = args.map(OsString::into_vec);
    let invalid = |word: &[u8]| format!("invalid option: \"{}\"", String::from_utf8_lossy(word));
    while let Some(word) = args.next() {
        let Some(letters) = word.strip_prefix(b"-") else {
            return Err(invalid(&word));
        };
        for (place, letter) in letters.iter().enumerate() {
            match letter {
                b'?' | b'h' => (asked.help, asked.version) = (true, true),
                b'v' => asked.version = true,
                b'V' => (asked.version, asked.options) = (true, true),
                b't' => asked.test = true,
                b'T' => (asked.test, asked.dump) = (true, true),
                b'q' => asked.quiet = true,
                b's' | b'p' | b'e' | b'c' | b'g' => {
                    let rest = &letters[place + 1..];
                    let value = match rest.is_empty() {
                        true => args.next().filter(|value| !value.is_empty()),
                        false => Some(rest.to_vec()),
                    };
                    let what = match letter {
                        b'p' => "directory name",
                        b'e' | b'c' => "file name",
                        _ => "parameter",
                    };
                    let letter = char::from(*letter);
                    let value = value.ok_or(format!("option \"-{letter}\" requires {what}"))?;
                    match letter {
                        's' => {
                            asked.signal = Some(match &value[..] {
                                b"stop" => signals::STOP,
                                b"quit" => signals::QUIT,
                                b"reopen" => signals::REOPEN,
                                b"reload" => signals::RELOAD,
                                _ => return Err(invalid(&[b"-s ", &value[..]].concat())),
                            });
                        }
                        'p' => asked.prefix = Some(value),
                        'e' => asked.error_log = Some(value),
                        'c' => asked.configuration = Some(value),
                        _ => asked.directives = value,
                    }
                    break;
                }
                letter => return Err(invalid(&[*letter])),
            }
        }
    }
    Ok(asked)
}

/// The zone of the times in the logs.
pub fn zone() -> bu_time::Zone {
    // The name that the process gets later can lie where the environment was.
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    let name = NAME.get_or_init(|| std::env::var("TZ").ok());
    bu_time::Zone::load(name.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc())
}

/// Where messages go before the server runs: to a log, and in short to standard error.
struct Start<'a> {
    clock: &'a Clock,
    files: &'a Files,
    logs: &'a [(LogFile, Level)],
}
impl Start<'_> {
    fn tell(&self, level: Level, text: &str) {
        report(self.files, self.clock, self.logs, level, None, text);
        let has_seen = self.logs.iter().any(|(file, _)| *file == STDERR);
        if !has_seen && level <= Level::Warn {
            complain(&format!("[{}] {text}", level.name()));
        }
    }
}
fn complain(text: &str) {
    let _ = writeln!(std::io::stderr(), "{}: {text}", called());
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let mut args = args;
    let own = args.next().unwrap_or_default();
    if Path::new(&own).file_name() == Some(OsStr::new(ORIGINAL)) {
        let _ = CALLED.set(ORIGINAL);
    }
    let args: Vec<_> = args.collect();
    if let [word] = &args[..] {
        let diag = bu_diag::Diagnostics(NAME);
        match word.as_bytes() {
            b"--version" => return diag.version(VERSION, 1),
            b"--help" => return diag.help(&usage(), 1),
            _ => (),
        }
    }
    let asked = match options(args.into_iter()) {
        Ok(asked) => asked,
        Err(text) => {
            complain(&text);
            return ExitCode::FAILURE;
        }
    };
    if asked.version {
        let _ = writeln!(
            std::io::stderr(),
            "{} version: {SERVER}, compatible with {COMPATIBLE}",
            called()
        );
        if asked.options {
            let _ = writeln!(
                std::io::stderr(),
                "TLS SNI support enabled\n\
                 configure arguments: --with-http_ssl_module --with-http_v2_module \
                 --with-http_v3_module --with-http_realip_module --with-http_auth_request_module \
                 --with-http_stub_status_module --with-http_sub_module \
                 --with-http_gzip_static_module --with-http_gunzip_module \
                 --with-http_secure_link_module --with-http_random_index_module \
                 --with-http_dav_module --with-http_addition_module --with-http_slice_module \
                 --with-stream --with-stream_ssl_module --with-stream_ssl_preread_module \
                 --with-stream_realip_module --with-mail --with-mail_ssl_module"
            );
        }
        if asked.help {
            let _ = std::io::stderr().write_all(usage().as_bytes());
        }
        if !asked.test {
            return ExitCode::SUCCESS;
        }
    }
    match start(asked) {
        Ok(code) => code,
        Err(error) => {
            complain(&format!("[alert] {}", bu_diag::file_error(&error)));
            ExitCode::FAILURE
        }
    }
}

fn start(asked: Asked) -> std::io::Result<ExitCode> {
    let absolute = |base: &[u8], path: Vec<u8>| match path.starts_with(b"/") {
        true => path,
        false => [base, &path].concat(),
    };
    let mut prefix = asked.prefix.unwrap_or_else(|| PREFIX.into());
    if !prefix.ends_with(b"/") {
        prefix.push(b'/');
    }
    let path = absolute(
        &prefix,
        asked.configuration.unwrap_or_else(|| CONFIGURATION.into()),
    );
    let error_log = asked.error_log.filter(|path| path != b"stderr");
    let ways = Ways {
        path,
        error_log: error_log.map(|path| absolute(&prefix, path)),
        prefix,
        directives: asked.directives,
    };
    let clock = Clock::new(zone());
    let files = Files::default();
    let mut log = STDERR;
    if let Some(path) = &ways.error_log {
        match log::open(path) {
            Ok(_) => log = files.add(path),
            Err(error) => {
                let text = failure("open()", path, &error);
                complain(&format!("[alert] could not open error log file: {text}"));
            }
        }
        let _ = files.open(None);
    }
    let logs = [(log, Level::Notice)];
    let first = Start {
        clock: &clock,
        files: &files,
        logs: &logs,
    };
    let shown = String::from_utf8_lossy(&ways.path).into_owned();
    let speaks = asked.test && !asked.quiet;
    let has_failed = Cell::new(false);
    let fail = |start: &Start, level, text: &str| {
        start.tell(level, text);
        if asked.test {
            complain(&format!("configuration file {shown} test failed"));
        }
        has_failed.set(true);
        Ok(ExitCode::FAILURE)
    };
    let holds = RefCell::new(|| {
        if speaks {
            complain(&format!("the configuration file {shown} syntax is ok"));
        }
    });
    let tell = |level, text: &str| match text {
        read::HOLDS => (holds.borrow_mut())(),
        text => first.tell(level, text),
    };
    let (config, dump) = match read::configuration(&ways, zone(), (None, None), &tell) {
        Ok(read) => read,
        Err(Fault::Here(text)) => return fail(&first, Level::Emerg, &text),
        Err(Fault::Placed(level, text)) => return fail(&first, level, &text),
    };
    if let Some(signal) = asked.signal {
        first.tell(Level::Notice, "signal process started");
        return Ok(match master::send(&config, signal) {
            Ok(()) => ExitCode::SUCCESS,
            Err((level, text)) => {
                first.tell(level, &text);
                ExitCode::FAILURE
            }
        });
    }
    // From here on the messages go where the configuration says.
    let second = Start {
        clock: &clock,
        files: &config.logs,
        logs: config
            .main
            .error_log
            .as_deref()
            .map_or(&logs[..], |logs| logs),
    };
    let tell = |level, text: &str| second.tell(level, text);
    let pid = match master::open_pid(&config) {
        Ok(file) => file,
        Err(text) => return fail(&second, Level::Emerg, &text),
    };
    let workers = config.main.workers();
    let when = match asked.test {
        true => listen::When::Never,
        false => listen::When::Now,
    };
    if let Err(text) = listen::open(&config.listeners, &[], workers, when, &tell) {
        return fail(&second, Level::Emerg, &text);
    }
    if !asked.test {
        if let Err(text) = master::prepare_names(&config) {
            return fail(&second, Level::Emerg, &text);
        }
        return master::run(&ways, config, pid);
    }
    if asked.dump {
        let mut out = std::io::stdout().lock();
        for (path, bytes) in dump {
            writeln!(out, "# configuration file {path}:")?;
            out.write_all(&bytes)?;
            out.write_all(b"\n")?;
        }
        out.flush()?;
    }
    if speaks {
        complain(&format!("configuration file {shown} test is successful"));
    }
    Ok(ExitCode::SUCCESS)
}

#[test]
fn the_options() {
    let ask = |words: &[&str]| options(words.iter().map(OsString::from));
    let asked = ask(&["-tcok.conf", "-p", "/x", "-qg", "daemon off;"]).unwrap();
    assert!(asked.test && asked.quiet && !asked.version);
    assert_eq!(asked.configuration.as_deref(), Some(&b"ok.conf"[..]));
    assert_eq!(asked.prefix.as_deref(), Some(&b"/x"[..]));
    assert_eq!(asked.directives, b"daemon off;");
    assert_eq!(
        ask(&["-s", "foo"]).unwrap_err(),
        "invalid option: \"-s foo\""
    );
    assert_eq!(ask(&["-tx"]).unwrap_err(), "invalid option: \"x\"");
    assert_eq!(
        ask(&["-c"]).unwrap_err(),
        "option \"-c\" requires file name"
    );
}
