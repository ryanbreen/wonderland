//! sulogin: root's password, or Control-D to go on, before a maintenance
//! shell on the console.
use super::{
    complain,
    config::Config,
    decimal, failed, has,
    input::{self, Held, Input, Stop},
    launch::{self, Session, Start},
    log, parse, quoted, root,
    session::{self, LoginDefs, Status},
    value,
};
use bu_accounts::Account;
use bu_opt::{Arg, Spec};
use bu_sys::{
    signal::{Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP},
    terminal::{iflag, lflag, oflag, TCSANOW},
    Termios,
};
use bu_utmp::session::{Origin, Store};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

const NAME: &str = "sulogin";
const HELP: &str = "\
Usage: sulogin [OPTION]... [TTY]
Ask for root's password and start a maintenance shell on TTY, or on this
terminal. Control-D leaves without a shell.

  -e, --force              start the shell without a password when root's
                             account is locked or cannot be read
  -p, --login-shell        start a login shell
  -t, --timeout=SECONDS    leave when nothing is typed in this time
  -h, --help               show this help and exit
  -V, --version            show version information and exit

$SUSHELL or $sushell names the shell. The default is the one in root's
account, and then /bin/sh.
";
const SPECS: &[Spec] = &[
    Spec::new("force", Some('e'), Arg::Flag),
    Spec::new("login-shell", Some('p'), Arg::Flag),
    Spec::new("timeout", Some('t'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const PROMPT: &[u8] = b"Enter root password for system maintenance\n(or press Control-D to continue): ";

pub fn main(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match parse(NAME, version, HELP, SPECS, &args) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    match run(&parsed) {
        Ok(status) => status.into(),
        Err(why) => {
            complain(NAME, &[&why]);
            ExitCode::FAILURE
        }
    }
}

fn run(parsed: &bu_opt::Parsed) -> Result<u8, Vec<u8>> {
    let timeout = value(parsed, "timeout")
        .map(|text| {
            decimal(text)
                .filter(|&n| n <= u32::MAX.into())
                .ok_or_else(|| quoted("invalid timeout argument", text.as_bytes()))
        })
        .transpose()?;
    if cfg!(target_os = "macos") {
        return Err(super::UNSUPPORTED.into());
    }
    if (session::real_uid(), bu_sys::user_ids().1) != (0, 0) {
        return Err("only superuser can run this program".into());
    }
    let text = |e: std::io::Error| bu_diag::file_error(&e);
    if let Some(tty) = parsed.operands.first() {
        attach(tty)?;
    }
    let tty = session::stdin_terminal().unwrap_or_else(|| "-".into());
    let stdin = std::io::stdin();
    let signals = [SIGHUP, SIGTERM];
    let deadline = timeout
        .filter(|&n| n > 0)
        .map(|n| Instant::now() + Duration::from_secs(n));
    let input = Input::new(stdin.as_fd(), deadline, &signals);
    let ignored = Held::set(&[SIGINT, SIGQUIT, SIGTSTP], Sigaction::ignore()).map_err(text)?;
    let ending = input.catch().map_err(text)?;
    let stopped = |stop: Stop| match stop {
        Stop::Signal(sig) => input::die(sig),
        Stop::Failed(why) => Err(why.into()),
        Stop::End => Ok(0),
        Stop::Timeout => {
            input.print(TIMED_OUT);
            Ok(0)
        }
    };
    // The console's modes for a maintenance session, as the reference sets
    // them before its first prompt, or no modes when standard input is no
    // terminal.
    let sane = Sane::set(stdin.as_fd());

    let force = has(parsed, "force");
    let found = session::inspect(root(), "root");
    let usable = found
        .as_ref()
        .is_ok_and(|status| status.entry.password_usable());
    // --force skips the password only when root has no password: its field is off,
    // or the files are missing or damaged. A root password this command
    // cannot check, such as one of a method that is missing here, refuses as
    // without --force.
    let unchecked = !usable && session::holds_password(root(), "root");
    // An empty field is no lock. As in the original, Enter is enough then.
    let open = found.as_ref().is_ok_and(|status| status.entry.empty());
    if !usable {
        if !(force || open) || unchecked {
            input.print(b"\nCannot open access to console, ");
            input.print(match &found {
                Ok(status) if unchecked && status.entry.lacks_program() => {
                    b"the password of root cannot be checked:\n\
                      this needs /usr/libexec/yescrypt-hash, which only root may be able to change.\n"
                }
                _ if unchecked => {
                    b"the password of root cannot be checked:\n\
                      its hash is damaged, or of a method that is not supported here.\n"
                }
                Ok(_) => b"the root account is locked.\n".as_slice(),
                Err(_) => b"the root account cannot be read.\n",
            });
            input.print(b"See sulogin(8) man page for more details.\n\nPress Enter to continue.\n");
            return match key(&input, sane.as_ref()) {
                Err(Stop::Signal(sig)) => input::die(sig),
                Err(Stop::Timeout) => {
                    input.print(TIMED_OUT);
                    Ok(0)
                }
                _ => Ok(1),
            };
        }
        // Someone at the console still has to ask for the shell.
        input.print(b"Press Enter for system maintenance\n(or press Control-D to continue): ");
        if let Err(stop) = key(&input, sane.as_ref()) {
            return stopped(stop);
        }
    }
    if let Some(status) = found.as_ref().ok().filter(|_| usable) {
        if let Err(stop) = authenticate(&input, status, &tty, sane.as_ref()) {
            return stopped(stop);
        }
    }
    log(
        NAME,
        "root",
        "root",
        &tty,
        None,
        match (usable, open) {
            (true, _) => "",
            (_, true) => "no-password",
            _ => "force",
        },
    )
    .unwrap_or_else(|missed| complain(NAME, &[b"auth log: ", missed.why.as_bytes()]));
    drop((ignored, ending));
    // The maintenance shell talks to the console on its three standard streams, so its
    // prompt and errors reach the person at it.
    if sane.is_some() {
        let console = stdin.as_fd().try_clone_to_owned().map_err(text)?;
        for target in [1, 2] {
            bu_sys::launch::redirect(&console, target).map_err(text)?;
        }
        // A copy that landed on a closed standard stream stays open as it.
        if std::os::fd::AsRawFd::as_raw_fd(&console) <= 2 {
            let _ = std::os::fd::IntoRawFd::into_raw_fd(console);
        }
    }

    let account = match found {
        Ok(status) => status.entry.account,
        Err(_) => Account {
            name: "root".into(),
            uid: 0,
            gid: 0,
            gecos: String::new(),
            home: "/root".into(),
            shell: "/bin/sh".into(),
            groups: vec![0],
        },
    };
    let chosen = ["SUSHELL", "sushell"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|shell| !shell.is_empty());
    let mut status = 1;
    // Each start returns only when its shell cannot run.
    for shell in [
        chosen,
        Some(OsString::from(&account.shell)),
        Some("/bin/sh".into()),
    ]
    .into_iter()
    .flatten()
    {
        let paths = launch::LOGIN_ROOT_PATH;
        let term = crate::default_term(tty.as_bytes());
        let mut env = launch::login_env(&account, &Config::default(), paths, Some(term), |_| true);
        env.insert("SHELL".into(), shell.clone());
        status = Start {
            noexec: false,
            open: None,
            shell_scripts: false,
            tape: None,
            ended: None,
            opened: None,
            root: None,
            directory: None,
            timeout: None,
            name: NAME,
            account: &account,
            umask: LoginDefs::read(root()).new_umask(),
            limits: &[],
            rules: None,
            ceilings: &[],
            enter_home: true,
            env,
            arg0: launch::arg0(&shell, has(parsed, "login-shell")),
            file: shell,
            args: Vec::new(),
            greet: None,
        }
        .run(Session::Same);
    }
    Ok(status)
}

const TIMED_OUT: &[u8] = b"sulogin: Timed out\n\n\n";

use crate::tflag as flag;

/// The modes a maintenance prompt starts from: flow control both ways, line
/// editing with echo, and a hangup when the last descriptor closes.
struct Sane {
    modes: Termios,
}
impl Sane {
    fn set(fd: BorrowedFd<'_>) -> Option<Self> {
        let mut modes = bu_sys::terminal_attributes(fd).ok()?;
        modes.c_iflag = iflag::IXON | flag::IXOFF;
        modes.c_oflag = oflag::OPOST | oflag::ONLCR;
        modes.c_cflag |= flag::HUPCL;
        modes.c_lflag =
            lflag::ISIG | lflag::ICANON | lflag::ECHO | lflag::ECHOE | lflag::ECHOK | flag::ECHOKE;
        bu_sys::set_terminal_attributes(fd, TCSANOW, &modes).ok()?;
        Some(Self { modes })
    }
    /// For a shell on a terminal whose Enter key sends a carriage return.
    fn map_return(&self, fd: BorrowedFd<'_>) {
        let mut modes = self.modes;
        modes.c_iflag |= iflag::ICRNL;
        let _ = bu_sys::set_terminal_attributes(fd, TCSANOW, &modes);
    }
}

/// Wait for Enter, one key at a time with the echo off. Control-D ends the
/// wait without it. A carriage return from the terminal turns on its mapping
/// to a newline for the shell that follows.
fn key(input: &Input<'_>, sane: Option<&Sane>) -> Result<(), Stop> {
    if let Some(sane) = sane {
        let mut raw = sane.modes;
        raw.c_iflag = 0;
        raw.c_lflag = 0;
        let _ = bu_sys::set_terminal_attributes(input.fd, TCSANOW, &raw);
    }
    let read = loop {
        match input.byte() {
            Ok(b'\r') => break Ok(true),
            Ok(b'\n') => break Ok(false),
            Ok(4) => break Err(Stop::End),
            Ok(_) => {}
            Err(stop) => break Err(stop),
        }
    };
    input.print(b"\r\n");
    if let Some(sane) = sane {
        match read {
            Ok(true) => sane.map_return(input.fd),
            _ => drop(bu_sys::set_terminal_attributes(input.fd, TCSANOW, &sane.modes)),
        }
    }
    read.map(|_| ())
}

/// The Enter key may send a carriage return that the terminal does not map, as
/// `Sane` leaves it, and then ends the password as well.
fn authenticate(
    input: &Input<'_>,
    root_status: &Status,
    tty: &str,
    sane: Option<&Sane>,
) -> Result<(), Stop> {
    let defs = LoginDefs::read(root());
    loop {
        // Aging does not count here: this shell is for repairs.
        let read = input.keyed(PROMPT, false);
        input.print(b"\r\n");
        let (secret, end) = read?;
        if root_status.entry.check(&secret.0).matches {
            if let (Some(sane), b'\r') = (sane, end) {
                sane.map_return(input.fd);
            }
            return Ok(());
        }
        drop(secret);
        let _ = log(NAME, "root", "root", tty, Some("password"), "");
        let origin = Origin::local(tty.as_bytes());
        let _ = Store(root()).refused(&origin, std::process::id(), b"root");
        defs.fail_wait();
        input.print(b"Login incorrect\n\n");
    }
}

/// Serve the named terminal in a session of its own.
fn attach(tty: &OsStr) -> Result<(), Vec<u8>> {
    let path = Path::new("/dev").join(tty);
    let fail = |e: std::io::Error| failed(path.as_os_str().as_bytes(), &e);
    if !bu_sys::launch::group_leader().map_err(fail)? {
        bu_sys::process::setsid().map_err(fail)?;
    }
    let file = File::options()
        .read(true)
        .write(true)
        .open(&path)
        .map_err(fail)?;
    for target in 0..=2 {
        bu_sys::launch::redirect(&file, target).map_err(fail)?;
    }
    // A session that already has a terminal keeps it. The prompt still works.
    let _ = bu_sys::accounts::session::set_controlling_terminal(std::io::stdin().as_fd());
    Ok(())
}
