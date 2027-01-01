//! sshd(8), the SSH server.
//!
//! The command line and sshd_config(5) are read on macOS, Linux, FreeBSD, and
//! Breenix, and `-t` checks them and the host keys there. Linux, FreeBSD, and
//! Breenix serve connections (`server.rs`); elsewhere sshd stops after the
//! check with a diagnostic.
#![forbid(unsafe_code)]

use bu_ssh::patterns;

#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "breenix",
    test
))]
mod access;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod command;
mod config;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod connection;
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "breenix",
    test
))]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod door;
mod file;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod forward;
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "breenix",
    test
))]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod grant;
#[cfg_attr(target_os = "macos", allow(dead_code, unused_macros, unused_imports))]
mod journal;
mod keys;
mod keywords;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod login;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod pam;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod password;
#[cfg(any(target_os = "breenix", test))]
mod peer;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod penalty;
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "breenix",
    test
))]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod pid;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod server;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod session;
mod show;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod steps;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod terminal;
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
mod ticket;
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "breenix",
    test
))]
mod visit;

use bu_ssh::{log::Level, system};
use config::{Settings, Task};
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
    sync::atomic::{AtomicBool, Ordering},
};

const HELP: &str = "\
Usage: sshd [-46DdeGiqTtV] [-C CONNECTION] [-c CERTIFICATE] [-E LOG] [-f CONFIG]
            [-g TIME] [-h HOST_KEY] [-o LINE] [-p PORT] [-u COLUMNS]
Serve SSH logins, commands, SFTP, and forwarding for the accounts on this system.
A login needs the password of the account, or a public key or a certificate that
the account's ~/.ssh/authorized_keys lists. PasswordAuthentication no and
KbdInteractiveAuthentication no in the configuration leave only the keys.

  -4, -6         listen on IPv4 or on IPv6 addresses only
  -C CONNECTION  with -T, show the configuration for a connection, such as
                 user=NAME,addr=ADDRESS
  -c CERTIFICATE show clients this certificate of a host key
  -D             stay in the foreground instead of detaching
  -d             serve one connection in the foreground, and write to standard
                 error what happens; -dd and -ddd write more
  -E LOG         add the log to the end of this file
  -e             write the log to standard error instead of the log of the system
  -f CONFIG      read CONFIG instead of /etc/ssh/sshd_config
  -G             show the configuration without a look at the host keys
  -g TIME        give a login this long instead of LoginGraceTime
  -h HOST_KEY    read a host key from HOST_KEY (Ed25519, ECDSA, or RSA)
  -i             serve the one connection on standard input and output
  -o LINE        use LINE before those of the configuration file
  -p PORT        listen on PORT instead of the configured ports (22)
  -q             say nothing, in the log or about the configuration
  -T             check the configuration and host keys, and show the settings
  -t             check the configuration and host keys, then exit
  -u COLUMNS     record names of clients up to this length, and addresses
                 instead of longer ones; 0 records addresses only
  -V             show the version and exit
      --only-port=PORT
                 listen on PORT alone, also at an address that the
                 configuration has with another port
      --help     show this help and exit
      --version  show the version and exit

Linux, FreeBSD, and Breenix can serve connections. Elsewhere, use -t, -T, or -G.
";

/// -q: the log says nothing.
pub(crate) static QUIET: AtomicBool = AtomicBool::new(false);
/// -i without -d, -E, or -e: nothing goes to standard error.
pub(crate) static AWAY: AtomicBool = AtomicBool::new(false);

/// How a run ends: the status, after any diagnostic went to standard error.
pub(crate) struct Exit(pub u8);

pub(crate) fn report(lines: &[&[u8]], status: u8) -> Exit {
    write_lines(lines, b"\n");
    Exit(status)
}

/// Log lines, which end in CR LF on standard error as the reference's do
/// (its log keeps a terminal in raw mode readable). Other diagnostics end
/// in LF. With -i standard error may lead to the client, and they go to the
/// log of the system.
pub(crate) fn log(lines: &[&[u8]], status: u8) -> Exit {
    if QUIET.load(Ordering::Relaxed) {
        return Exit(status);
    }
    if !AWAY.load(Ordering::Relaxed) {
        write_lines(lines, b"\r\n");
        return Exit(status);
    }
    let level = if status == 0 {
        Level::Info
    } else {
        Level::Error
    };
    for line in lines {
        system::send(level, &String::from_utf8_lossy(line));
    }
    Exit(status)
}

fn write_lines(lines: &[&[u8]], end: &[u8]) {
    let mut err = io::stderr().lock();
    for line in lines {
        let _ = err.write_all(line).and_then(|()| err.write_all(end));
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let settings = match config::command_line(argv.skip(1)) {
        Ok(config::Request::Serve(settings)) => *settings,
        Ok(config::Request::Help) => return print(HELP.as_bytes()),
        Ok(config::Request::Version) => {
            let line = bu_diag::version_line("sshd", env!("CARGO_PKG_VERSION"));
            return print(format!("{line}\n").as_bytes());
        }
        Ok(config::Request::Sftp(args)) => {
            return sftp_worker(sftp_server::read(&args, &own_name()))
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
        Ok(config::Request::ConfinedSftp(args)) => return session::confined_sftp(&args),
        Err(Exit(status)) => return ExitCode::from(status),
    };
    match run(settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Exit(status)) => ExitCode::from(status),
    }
}

fn print(text: &[u8]) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut out = bu_sys::stdout();
    match out.write_all(text).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let reason = bu_diag::file_error(&error);
            report(&[format!("sshd: write error: {reason}").as_bytes()], 1);
            ExitCode::FAILURE
        }
    }
}

fn run(mut settings: Settings) -> Result<(), Exit> {
    config::read(&mut settings)?;
    if settings.task != Task::ShowAlone {
        let keys = keys::load_all(&settings)?;
        match settings.task {
            Task::Serve => return serve(settings, keys),
            Task::Check => return Ok(()),
            _ => {}
        }
    }
    let mut connection = settings.connection.take();
    if let Some(connection) = &mut connection {
        connection.groups = connection
            .user
            .as_deref()
            .map_or_else(Vec::new, file::groups_of);
    }
    let port = connection.as_ref().and_then(|connection| connection.port);
    if settings.config.port_asked && port.is_none() {
        let line =
            "'Match LocalPort' in configuration but 'lport' not in connection test specification.";
        return Err(log(&[line.as_bytes()], 255));
    }
    match print(&show::text(&settings, connection.as_ref())) {
        ExitCode::SUCCESS => Ok(()),
        _ => Err(Exit(1)),
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
fn serve(settings: Settings, keys: keys::Loaded) -> Result<(), Exit> {
    server::run(settings, keys)
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "breenix")))]
fn serve(_: Settings, _: keys::Loaded) -> Result<(), Exit> {
    Err(report(
        &[b"sshd: serving SSH connections needs Linux, FreeBSD, or Breenix; only -t, -T, and -G run on this system"],
        1,
    ))
}

/// The SFTP worker, which the server runs as the account for each "sftp"
/// subsystem request.
fn sftp_worker(task: Result<sftp_server::Task, (String, u8)>) -> ExitCode {
    match task {
        Ok(sftp_server::Task::Serve(terms)) => sftp_server::work(&terms),
        _ => ExitCode::FAILURE,
    }
}
fn own_name() -> String {
    let user = bu_sys::user_ids().0;
    let name = bu_sys::owner_name(user).unwrap_or_else(|| user.to_string().into());
    name.to_string_lossy().into_owned()
}
