//! A privileged parent checks who the client is, and records the session. A
//! child serves the files, after it takes the user's supplementary groups,
//! group IDs, and user IDs.
use super::{
    control::Control,
    names::Place,
    session::{refuse, say, Event, Session, Who},
    Log, Options,
};
use bu_accounts::{self as accounts, parse::PasswordAge, Account};
use bu_login::session::{self, LoginDefs, Secret, NOLOGIN};
use bu_sys::{
    shell::{self, Fork},
    signal::{self, Sigaction, SIGCHLD},
    socket::{self, Setting},
};
use bu_utmp::session::{Origin, Store};
use std::{
    env,
    ffi::CString,
    fs::{self, File},
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    os::{fd::AsFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};

/// How long a client can take to log in.
const LOGIN: Duration = Duration::from_secs(120);
/// How long a client can take to read a reply.
const REPLY: Duration = Duration::from_secs(60);
/// The wrong passwords of one connection.
const FAILURES: u32 = 5;
/// The sessions at once with -D, and those of one client.
pub(crate) const SESSIONS: usize = 128;
pub(crate) const SESSIONS_OF_ONE: usize = 32;
/// Whether the passwords and login records of this system are in files that this
/// program knows.
const PASSWORDS: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

pub(super) fn run(opts: Options) -> io::Result<u8> {
    bu_sys::ignore_sigpipe()?;
    let log = Log::open();
    if !opts.daemon {
        let stream = TcpStream::from(io::stdin().as_fd().try_clone_to_owned()?);
        if let Err(e) = stream.peer_addr() {
            let why = bu_diag::file_error(&e);
            return Err(io::Error::other(format!(
                "standard input is not a connection from inetd: {why}"
            )));
        }
        return Ok(serve(stream, opts, log));
    }
    // Detach first, as the reference does: the command returns at once, and
    // the server reports a failure to listen through syslog.
    if let Fork::Parent(_) = shell::fork()? {
        return Ok(0);
    }
    bu_sys::process::setsid()?;
    let pidfile = match &opts.pidfile {
        Some(file) => env::current_dir().ok().map(|here| here.join(file)),
        None => None,
    };
    env::set_current_dir("/")?;
    let null = File::options().read(true).write(true).open("/dev/null")?;
    for fd in 0..3 {
        bu_sys::launch::redirect(&null, fd)?
    }
    let port = bu_inet::service(b"ftp", b"tcp").unwrap_or(21);
    let listener = listen(port, opts.family).inspect_err(|e| {
        let why = bu_diag::file_error(e);
        log.error(format!("cannot listen on port {port}: {why}").as_bytes());
    })?;
    if let Some(file) = pidfile {
        if let Err(e) = fs::write(&file, format!("{}\n", std::process::id())) {
            let why = bu_diag::file_error(&e);
            log.error(format!("cannot write {}: {why}", file.display()).as_bytes());
        }
    }
    signal::sigaction(SIGCHLD, Some(&Sigaction::default_action()), None)?;
    let stream = accept_session(listener, shell::fork, |hang| {
        shell::wait(-1, hang, false).map(|r| r.map(|(pid, _)| pid))
    })?;
    Ok(serve(stream, opts, Log::open()))
}

/// Listen on IPv6 and IPv4, or on one of them.
fn listen(port: u16, six: Option<bool>) -> io::Result<TcpListener> {
    let four = || TcpListener::bind((Ipv4Addr::UNSPECIFIED, port));
    if six == Some(false) {
        return four();
    }
    let address = SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
    let both = socket::create(address, socket::Kind::Stream).and_then(|socket| {
        let only = i32::from(six == Some(true));
        socket::set(socket.as_fd(), Setting::OnlySix, only)?;
        socket::set(socket.as_fd(), Setting::ReuseAddress, 1)?;
        socket::set_local(socket.as_fd(), address)?;
        socket::set_listening(socket.as_fd(), 128)?;
        Ok(TcpListener::from(socket))
    });
    match both {
        // A system without IPv6 still has IPv4.
        Err(e) if six.is_none() && e.kind() != io::ErrorKind::AddrInUse => four(),
        result => result,
    }
}

/// What counts as one client: an IPv4 address, or an IPv6 network of 64 bits,
/// in which one host can have every address (RFC 4291 section 2.5.4).
pub(crate) fn client(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() >> 64 << 64).into(),
        ip => ip,
    }
}

pub(crate) fn accept_session(
    listener: TcpListener,
    mut fork: impl FnMut() -> io::Result<Fork>,
    mut reap: impl FnMut(bool) -> io::Result<Option<i32>>,
) -> io::Result<TcpStream> {
    let mut sessions = Vec::with_capacity(SESSIONS);
    loop {
        let (mut stream, peer) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                sleep(Duration::from_millis(100));
                continue;
            }
        };
        while !sessions.is_empty() {
            match reap(false) {
                Ok(Some(pid)) => sessions.retain(|&(child, _)| child != pid),
                Ok(None) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        // RFC 959 §5.4. Refuse excess sessions with a nonblocking write.
        let peer = client(peer.ip());
        if sessions.len() >= SESSIONS
            || sessions.iter().filter(|&&(_, ip)| ip == peer).count() >= SESSIONS_OF_ONE
        {
            if stream.set_nonblocking(true).is_ok() {
                let _ = stream.write_all(b"421 Too many sessions\r\n");
            }
            continue;
        }
        match fork() {
            Ok(Fork::Child) => return Ok(stream),
            Ok(Fork::Parent(pid)) => sessions.push((pid, peer)),
            Err(_) => sleep(Duration::from_millis(100)),
        }
    }
}

/// Whether /etc/ftpusers names one of these.
fn denied(names: &[&[u8]]) -> bool {
    match bu_inet::config("/etc/ftpusers") {
        Ok(file) => listed(&file, names),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}
fn listed(file: &[u8], names: &[&[u8]]) -> bool {
    file.split(|&b| b == b'\n').any(|line| {
        bu_inet::fields(line)
            .next()
            .is_some_and(|name| names.contains(&name))
    })
}

/// The account that anonymous clients share. The `ftp` of macOS is Apple's own, with a
/// home that not even root can fill.
const GUEST: &str = if cfg!(target_os = "macos") {
    "anonymous"
} else {
    "ftp"
};

fn anonymous(user: &[u8]) -> bool {
    matches!(user, b"ftp" | b"anonymous")
}

struct Login {
    account: Account,
    guest: bool,
    /// Whether the home becomes the root of the session.
    confined: bool,
}

/// The account of anonymous clients, if the system lets them in. It
/// needs no password, no shell, and no login of its own.
fn guest(log: &Log) -> Option<Login> {
    if denied(&[b"ftp", b"anonymous"]) {
        return None;
    }
    let account = if PASSWORDS {
        let found = session::inspect(Path::new("/"), GUEST).ok()?;
        if found.expired {
            return None;
        }
        found.entry.account
    } else {
        let user = bu_sys::accounts::database::user(GUEST.as_bytes())?;
        Account {
            groups: user.group_ids(),
            name: GUEST.into(),
            uid: user.uid,
            gid: user.gid,
            gecos: String::new(),
            home: String::from_utf8(user.home).ok()?,
            shell: String::new(),
        }
    };
    let safe = if account.uid == 0 || account.gid == 0 || account.groups.contains(&0) {
        Err("the account has root's user or group ID".into())
    } else {
        safe_root(&account)
    };
    if let Err(why) = safe {
        log.error(format!("no anonymous sessions: {why}").as_bytes());
        return None;
    }
    Some(Login {
        account,
        guest: true,
        confined: true,
    })
}

/// Whether a home can become the root of a session: nobody else may be able
/// to replace it between this look and chroot(2).
fn safe_root(account: &Account) -> Result<(), String> {
    let home = Path::new(&account.home);
    if !home.is_absolute() || home.parent().is_none() {
        return Err(format!(
            "{} cannot be the root of a session",
            home.display()
        ));
    }
    let mut path = PathBuf::new();
    for part in home.components() {
        path.push(part);
        let shown = path.display();
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("{shown}: {}", bu_diag::file_error(&e)))?;
        let owned = meta.uid() == 0 || path == home && meta.uid() == account.uid;
        if !meta.is_dir() {
            return Err(format!("{shown} is not a directory"));
        }
        if !owned || path != home && meta.mode() & 0o022 != 0 {
            return Err(format!("others can change {shown}"));
        }
    }
    Ok(())
}

/// Whether this account may use FTP, whatever its password.
fn admitted(status: &session::Status, defs: &LoginDefs, from: &str) -> bool {
    let account = &status.entry.account;
    let root = defs.root_login.unwrap_or(!cfg!(target_os = "breenix"));
    status.shell_listed
        && !status.expired
        && (account.uid != 0 || root)
        && !denied(&[account.name.as_bytes()])
        && session::barred(account, None, Some(from)).is_none()
}

/// A refusal has the name for the log and the reason. That is only a name of the account
/// files: what a client sends in its place may be a password.
fn authenticate(name: &[u8], password: &Secret, defs: &LoginDefs, from: &str) -> Result<Login, (String, String)> {
    let name = std::str::from_utf8(name).unwrap_or_default();
    let found = session::inspect(Path::new("/"), name);
    let shown = found
        .as_ref()
        .map_or("UNKNOWN", |s| &s.entry.account.name)
        .to_owned();
    // An account that may not log in is refused before its password is looked
    // at. Afterward, the time of the refusal would tell a right password.
    let found = found.and_then(|status| {
        let current = status.age == PasswordAge::Current;
        let may = current && admitted(&status, defs, from) && bu_sys::user_ids() == (0, 0);
        may.then_some(status).ok_or_else(|| "not admitted".into())
    });
    let status = bu_login::su::check(found, password).map_err(|why| {
        // The administrator can do something about a hash that nobody checked.
        let why = if bu_login::su::unchecked(&why).is_some() { why } else { "login".into() };
        (shown, why)
    })?;
    let account = status.entry.account;
    let confined = match bu_inet::config("/etc/ftpchroot") {
        Ok(file) => listed(&file, &[account.name.as_bytes()]),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    };
    Ok(Login {
        account,
        guest: false,
        confined,
    })
}

fn audit(name: &str, refused: Option<&str>) {
    if !PASSWORDS {
        return;
    }
    let _ = accounts::log(
        Path::new("/"),
        &accounts::session::Record {
            program: "ftpd",
            user: name,
            target: name,
            tty: "ftp",
            refused,
            cmd: "",
        },
    );
}

/// The lines of a file as the first lines of a reply.
fn notice(code: &str, file: &str) -> Option<Vec<u8>> {
    let mut text = Vec::new();
    File::open(file)
        .ok()?
        .take(65536)
        .read_to_end(&mut text)
        .ok()?;
    let text = text.strip_suffix(b"\n").unwrap_or(&text);
    let lines = text.split(|&b| b == b'\n');
    Some(
        lines
            .flat_map(|line| [code.as_bytes(), b"- ", line, b"\r\n"].concat())
            .collect(),
    )
}

/// Serve one connection. The result is the exit status.
fn serve(stream: TcpStream, opts: Options, log: Log) -> u8 {
    let result = bu_sys::default_sigchld()
        .and_then(|()| stream.set_write_timeout(Some(REPLY)))
        .and_then(|()| Session::new(Control::new(stream), opts, log))
        .and_then(|mut session| {
            let result = converse(&mut session);
            if let Err(e) = &result {
                if session.options.logging > 0 {
                    session
                        .log
                        .info(&[b"lost connection: ", bu_diag::file_error(e).as_bytes()].concat());
                }
            }
            result
        });
    // Standard error is the client's connection, so nothing is said there.
    result.unwrap_or(1)
}

/// Tell a client that was silent for too long, and pass on every other error.
fn timed(session: &Session, limit: Duration, error: io::Error) -> io::Result<u8> {
    if error.kind() != io::ErrorKind::TimedOut {
        return Err(error);
    }
    let limit = format!(
        "Timeout ({} seconds): closing control connection.",
        limit.as_secs()
    );
    session.reply(&say("421", &[limit.as_bytes()]))?;
    Ok(1)
}

fn converse(session: &mut Session) -> io::Result<u8> {
    if session.options.logging > 0 {
        session
            .log
            .info(&[b"connection from ", &session.peer_name[..]].concat());
    }
    // An error other than a missing file closes the door too.
    let closed = Path::new(NOLOGIN).try_exists().unwrap_or(true);
    if closed {
        let mut reply = notice("530", NOLOGIN).unwrap_or_default();
        reply.extend(b"530 System not available.\r\n");
        session.reply(&reply)?;
        return Ok(0);
    }
    let mut hello = notice("220", "/etc/ftpwelcome").unwrap_or_default();
    let version = if session.options.quiet {
        String::new()
    } else {
        format!(" ({})", super::session::SOFTWARE)
    };
    let name = [
        &session.host[..],
        b" FTP server",
        version.as_bytes(),
        b" ready.",
    ]
    .concat();
    hello.extend(say("220", &[&name]));
    session.reply(&hello)?;
    let defs = LoginDefs::read(Path::new("/"));
    let mut failures = 0;
    loop {
        let Some(login) = admit(session, &defs, &mut failures)? else {
            return Ok(session_status(session));
        };
        match supervise(session, login)? {
            (_, Some(rest)) => session.control.resume(&rest),
            (status, None) => return Ok(status),
        }
        session.who = Who::Nobody;
    }
}

fn session_status(session: &Session) -> u8 {
    u8::from(session.control.failed)
}

/// Talk until someone has logged in, or the client goes.
fn admit(session: &mut Session, defs: &LoginDefs, failures: &mut u32) -> io::Result<Option<Login>> {
    let limit = match session.idle {
        Duration::ZERO => LOGIN,
        idle => idle.min(LOGIN),
    };
    let until = Instant::now() + LOGIN;
    let mut name: Option<Vec<u8>> = None;
    loop {
        let event = match session.talk(Some(until)) {
            Ok(event) => event,
            Err(e) => {
                session.control.failed = true;
                timed(session, limit, e)?;
                return Ok(None);
            }
        };
        let reply = match event {
            Event::Quit | Event::Gone => {
                session.reply(&say("221", &[b"Goodbye."]))?;
                return Ok(None);
            }
            Event::User(user, _) => {
                name = None;
                session.who = Who::Nobody;
                let reply = greet(session, &user, defs);
                if reply.starts_with(b"331") {
                    name = Some(user);
                    session.who = Who::Named;
                }
                reply
            }
            Event::Pass(password) => {
                let password = Secret(password);
                let Some(user) = name.take() else {
                    session.reply(&say("503", &[b"Login with USER first."]))?;
                    continue;
                };
                session.who = Who::Nobody;
                let result = if anonymous(&user) {
                    guest(&session.log).ok_or_else(|| (GUEST.to_owned(), "login".to_owned()))
                } else {
                    authenticate(&user, &password, defs, &session.peer.ip().to_string())
                };
                let (shown, why) = match result {
                    Ok(login) => return Ok(Some(login)),
                    Err(refusal) => refusal,
                };
                *failures += 1;
                record(session, |origin, store| {
                    let _ = store.refused(origin, std::process::id(), shown.as_bytes());
                });
                audit(&shown, Some(&why));
                if session.options.logging > 0 {
                    let from = &session.peer_name[..];
                    let line = [b"FTP LOGIN FAILED FROM ", from, b", ", shown.as_bytes()];
                    session.log.notice(&line.concat());
                }
                defs.fail_wait();
                let mut reply = say("530", &[b"Login incorrect."]);
                if *failures >= FAILURES {
                    let text = b"Service not available, closing control connection.";
                    reply.extend(say("421", &[text]));
                    session.reply(&reply)?;
                    return Ok(None);
                }
                reply
            }
        };
        session.reply(&reply)?;
    }
}

/// The reply to USER. It tells who can log in only with --non-rfc2577.
fn greet(session: &Session, user: &[u8], defs: &LoginDefs) -> Vec<u8> {
    let known = if anonymous(user) {
        if guest(&session.log).is_some() {
            return say("331", &[b"Guest login ok, type your name as password."]);
        }
        false
    } else if session.options.anonymous_only || !PASSWORDS {
        return say("530", &[b"Sorry, only anonymous ftp allowed"]);
    } else {
        !session.options.tell
            || std::str::from_utf8(user)
                .ok()
                .and_then(|user| session::inspect(Path::new("/"), user).ok())
                .is_some_and(|status| admitted(&status, defs, &session.peer.ip().to_string()))
    };
    if session.options.tell && !known {
        return say("530", &[b"User ", user, b" access denied."]);
    }
    say("331", &[b"Password required for ", user, b"."])
}

/// Hand the login records what they say of this connection.
fn record(session: &Session, write: impl FnOnce(&Origin<'_>, &Store<'_>)) {
    if !PASSWORDS {
        return;
    }
    let mut address = [0; 16];
    match session.peer.ip() {
        IpAddr::V4(ip) => address[..4].copy_from_slice(&ip.octets()),
        IpAddr::V6(ip) => address = ip.octets(),
    }
    let line = format!("ftp{}", std::process::id());
    let origin = Origin {
        line: line.as_bytes(),
        host: &session.peer_name,
        address,
    };
    write(&origin, &Store(Path::new("/")));
}

/// The work of the child, from the login on. The result is its exit status.
fn work(session: &mut Session, login: &Login, mut notify: io::PipeWriter) -> io::Result<u8> {
    let account = &login.account;
    let mut home = PathBuf::from(&account.home);
    if login.confined {
        bu_sys::process::chroot(&CString::new(account.home.as_bytes())?)?;
        env::set_current_dir("/")?;
        home = "/".into();
    }
    session::take_identity(account).map_err(io::Error::other)?;
    bu_sys::replace_umask(session.options.umask);
    if env::set_current_dir(&home).is_err() {
        env::set_current_dir("/")?;
        home = "/".into();
    }
    session.place = Place {
        home,
        confined: login.confined,
    };
    session.who = if login.guest {
        Who::Guest
    } else {
        Who::User(account.name.clone())
    };
    notify.write_all(&[1])?;
    if session.options.logging > 0 {
        let from = &session.peer_name[..];
        session.log.info(&match &session.who {
            Who::User(name) => [b"FTP LOGIN FROM ", from, b" as ", name.as_bytes()].concat(),
            _ => [b"ANONYMOUS FTP LOGIN FROM ", from].concat(),
        });
    }
    let mut hello = notice("230", "/etc/motd").unwrap_or_default();
    hello.extend(match &session.who {
        Who::User(name) => say("230", &[b"User ", name.as_bytes(), b" logged in."]),
        _ => say("230", &[b"Guest login ok, access restrictions apply."]),
    });
    session.reply(&hello)?;
    loop {
        match session.talk(None) {
            Err(e) => return timed(session, session.idle, e),
            Ok(Event::Quit) => {
                session.reply(&say("221", &[b"Goodbye."]))?;
                return Ok(0);
            }
            Ok(Event::Gone) => return Ok(session_status(session)),
            Ok(Event::User(..)) if session.place.confined => {
                session.reply(&say("530", &[b"Can't change user from guest login."]))?;
            }
            Ok(Event::User(_, line)) => {
                // Only the parent can check another password.
                notify.write_all(&session.control.rest(&line))?;
                return Ok(0);
            }
            Ok(Event::Pass(_)) => session.reply(&say("503", &[b"Login with USER first."]))?,
        }
    }
}

/// Run a session in a child. The result is its exit status, and what the client
/// said when it asked for another user.
fn supervise(session: &mut Session, login: Login) -> io::Result<(u8, Option<Vec<u8>>)> {
    if login.confined && !login.guest {
        if let Err(why) = safe_root(&login.account) {
            session
                .log
                .error(format!("no session for {}: {why}", login.account.name).as_bytes());
            let home = login.account.home.as_bytes();
            session.reply(&refuse(
                "550",
                home,
                &io::ErrorKind::PermissionDenied.into(),
            ))?;
            return Ok((1, None));
        }
    }
    let (mut ready, notify) = io::pipe()?;
    let child = match shell::fork()? {
        Fork::Child => {
            drop(ready);
            let status = work(session, &login, notify).unwrap_or(1);
            // The caller of this in the parent goes on with the records.
            std::process::exit(status.into());
        }
        Fork::Parent(pid) => pid,
    };
    drop(notify);
    let account = &login.account;
    let started = ready.read_exact(&mut [0]).is_ok();
    audit(&account.name, (!started).then_some("login"));
    record(session, |origin, store| {
        let _ = if started {
            let _ = store.last_login(origin, account.uid, account.name.as_bytes());
            store.started(origin, child as u32, account.name.as_bytes())
        } else {
            store.refused(origin, std::process::id(), account.name.as_bytes())
        };
    });
    if !started {
        session.reply(&say("530", &[b"Cannot start the session."]))?;
    }
    let mut rest = Vec::new();
    ready.read_to_end(&mut rest)?;
    let status = shell::wait(child, true, false)?;
    if started {
        record(session, |origin, store| {
            let _ = store.ended(origin);
        });
    }
    let status = status.and_then(|(_, status)| status.code()).unwrap_or(1);
    Ok((status as u8, (!rest.is_empty()).then_some(rest)))
}
