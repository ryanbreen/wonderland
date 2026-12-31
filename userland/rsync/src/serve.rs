//! The daemon: how it is started, and what it does for each client ahead of the ordinary protocol (rsyncd.conf(5) and
//! docs/rsync-protocol.md). A client is a stranger. It has a process of its own, which hears nothing of a module before
//! the client's address and password are settled, and which gives up its rights ahead of all that it does there.
use crate::{
    access::{self, Peer, Rights, SUMS},
    begin,
    conf::{list, variable, Conf, Values},
    daemon::{self, hello, reason, Wrong, EARLY},
    guest::{self, Guest},
    hooks, ids,
    link::{self, From, In, Out, Stop, To},
    modes,
    options::{Errors, Options},
    report,
    rules::{Rules, Way},
    say::{self, Log, Quit, Say, Shown, LIKE, REFUSED},
    attrs::Look,
    source,
    tree::{path, Tree},
    trust, wall, Known,
};
use bu_inet::{endpoints_of, lookup_reason, Family};
use bu_rsync::wire::Source;
use bu_sys::{
    accounts::{database, session::take_identity, try_lock_whole_file},
    process::{chroot, setsid},
    shell::{fork, replace, wait, Fork},
    signal::{self, Sigaction},
    socket::{self, Setting},
    Entry,
};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{fs::FileTypeExt, net::UnixStream},
    },
    sync::Arc,
    time::Duration,
};

const HELP: &str = include_str!("daemon.txt");
/// The longest line of a client.
const LINE: usize = 1023;
/// How many seconds a client has for its greeting and the name of the module, how many a person has to type a password,
/// and how many the client has for its arguments.
const GREETING: i64 = 15;
const TYPING: i64 = 60;
const PATIENCE: i64 = 30;
/// All arguments of a client together.
const MOST: usize = 1 << 22;
/// The most memory for one piece of a client's data.
const MOST_MEMORY: u64 = 1 << 30;
/// The status of a connection that ended ahead of the conversation, as the original has it.
const NOTHING_DONE: u8 = 255;

/// What the command line says.
struct Start {
    server: bool,
    detach: bool,
    config: Vec<u8>,
    /// Parameters that no file changes.
    given: Vec<Vec<u8>>,
    /// The options that a client has too.
    o: Options,
}
type Result<T> = std::result::Result<T, Quit>;

fn usage(text: impl std::fmt::Display) -> Quit {
    Quit::usage(format!("{text}\n(Type \"rsync --daemon --help\" for assistance with daemon mode.)"), "options.c(1596)")
}
/// Read ARGS. Nothing is the wish for help.
fn read(args: Vec<Vec<u8>>) -> Result<Option<Start>> {
    const WITH: &[&[u8]] = &[b"--address", b"--bwlimit", b"--log-file", b"--log-file-format", b"--port", b"--sockopts"];
    let (mut daemon, mut server, mut detach, mut config, mut given, mut shared) = (false, false, true, None, Vec::new(), Vec::new());
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let unknown = || usage(format!("rsync: {}: unknown option (in daemon mode)", Shown(&arg)));
        if arg == b"--" {
            break;
        }
        if let Some(letters) = arg.strip_prefix(b"-").filter(|letters| !letters.is_empty() && !letters.starts_with(b"-")) {
            for (at, letter) in letters.iter().enumerate() {
                match letter {
                    b'h' => return Ok(None),
                    b'v' | b'4' | b'6' => shared.push(vec![b'-', *letter]),
                    b'M' => {
                        let rest = &letters[at + 1..];
                        let rest = Some(rest.strip_prefix(b"=").unwrap_or(rest)).filter(|rest| !rest.is_empty()).map(<[u8]>::to_vec);
                        given.push(rest.or_else(|| args.next()).ok_or_else(|| usage(format!("rsync: {}: missing argument (in daemon mode)", Shown(&arg))))?);
                        break;
                    }
                    _ => return Err(unknown()),
                }
            }
            continue;
        }
        let (name, value) = match arg.iter().position(|b| *b == b'=').filter(|_| arg.starts_with(b"--")) {
            Some(at) => (&arg[..at], Some(arg[at + 1..].to_vec())),
            None => (&arg[..], None),
        };
        let value = |args: &mut dyn Iterator<Item = Vec<u8>>| {
            value.clone().or_else(|| args.next()).ok_or_else(|| usage(format!("rsync: {}: missing argument (in daemon mode)", Shown(&arg))))
        };
        match name {
            b"--daemon" => daemon = true,
            b"--server" => server = true,
            b"--detach" => detach = true,
            b"--no-detach" => detach = false,
            b"--help" => return Ok(None),
            b"--config" => config = Some(value(&mut args)?),
            b"--dparam" => given.push(value(&mut args)?),
            b"--verbose" | b"--no-verbose" | b"--ipv4" | b"--ipv6" => shared.push(arg.clone()),
            name if WITH.contains(&name) => shared.push([name, b"=", &value(&mut args)?[..]].concat()),
            name if name.starts_with(b"--") => return Err(unknown()),
            _ => {}
        }
    }
    if !daemon {
        return Err(usage("Daemon option(s) used without --daemon."));
    }
    if let Some(wrong) = given.iter().find(|one| !one.contains(&b'=')) {
        return Err(usage(format!("--dparam value is missing an '=': {}", Shown(wrong))));
    }
    let o = Options::read(shared.into_iter()).map_err(|quit| usage(format!("{} (in daemon mode)", quit.said)))?;
    if o.port > 0 {
        given.push(format!("port={}", o.port).into());
    }
    if let Some(address) = &o.address {
        given.push([b"address=", &address[..]].concat());
    }
    // Over a remote shell a user has a file of his own.
    let usual: &[u8] = if server && bu_sys::user_ids().1 != 0 { b"rsyncd.conf" } else { b"/etc/rsyncd.conf" };
    let config = source::absolute(&config.unwrap_or_else(|| usual.to_vec()));
    Ok(Some(Start { server, detach, config, given, o }))
}

pub fn main(args: Vec<Vec<u8>>) -> u8 {
    let plain = Say::new(&Options::default());
    let start = match read(args) {
        Ok(Some(start)) => start,
        Ok(None) => {
            plain.show(format!("{}\n{HELP}", crate::version(1)).as_bytes());
            plain.flush();
            return 0;
        }
        Err(quit) => {
            plain.end("client", &quit);
            return quit.code;
        }
    };
    modes::umask();
    let is_socket = io::stdin().as_fd().try_clone_to_owned().is_ok_and(|stdin| File::from(stdin).metadata().is_ok_and(|it| it.file_type().is_socket()));
    if start.server || is_socket {
        return serve_streams(&start, is_socket && !start.server);
    }
    let result = match Conf::read(&start.config, &start.given) {
        Ok(conf) => listen(&start, conf, &plain),
        Err(what) => Err(Quit::usage(format!("{what}\nFailed to parse config file: {}", Shown(&start.config)), "options.c(1584)")),
    };
    match result {
        Ok(()) => 0,
        Err(quit) => {
            plain.end("Receiver", &quit);
            quit.code
        }
    }
}

/// Serve the client that is at the standard streams, which are a connection or lead to a remote shell.
fn serve_streams(start: &Start, is_socket: bool) -> u8 {
    let since = crate::time::now();
    let Ok((To::File(to), From::File(from))) = crate::streams() else { return 14 };
    let Ok(null) = hooks::null() else { return 14 };
    // Nothing but this conversation may use them.
    for stream in 0..if is_socket { 3 } else { 2 } {
        if replace(null.as_raw_fd(), stream).is_err() {
            return 14;
        }
    }
    drop(null);
    let peer = if is_socket {
        from.try_clone().ok().and_then(|from| std::net::TcpStream::from(OwnedFd::from(from)).peer_addr().ok()).map(Peer::new)
    } else {
        // The first word is the address, and in two of them the port follows.
        let said = ["SSH_CONNECTION", "SSH_CLIENT", "REMOTE_HOST"].into_iter().find_map(variable).unwrap_or_default();
        let address = said.split(|b| *b == b' ').next().unwrap_or_default();
        bu_inet::parse_ip(address).map(|ip| Peer::new(SocketAddr::new(ip, 0)))
    };
    signals();
    let to = if is_socket { from.try_clone().unwrap_or(to) } else { to };
    let kept = load(start).and_then(|kept| give_up(&kept.conf.all).map(|()| kept));
    connection(start, kept, Wire { to, is_socket }, from, peer.unwrap_or_else(Peer::nobody), None, since)
}
/// The signals of a process that serves one client.
fn signals() {
    for number in [signal::SIGINT, signal::SIGTERM, signal::SIGHUP] {
        let _ = signal::sigaction(number, Some(&Sigaction::counted()), None);
    }
    let _ = signal::sigaction(signal::SIGCHLD, Some(&Sigaction::default()), None);
    for number in report::ASKING {
        let _ = signal::sigaction(*number, Some(&Sigaction::ignore()), None);
    }
}

fn no_listener(text: String) -> Quit {
    Quit::saying(10, "socket.c(699)", text)
}
/// The sockets for all addresses that this daemon has to listen at, and what is wrong with those that it cannot have.
fn sockets(o: &Options, conf: &Conf, say: &Say) -> Result<(Vec<TcpListener>, Vec<String>)> {
    let port = u16::try_from(conf.all.number("port")).unwrap_or(daemon::PORT);
    let backlog = i32::try_from(conf.all.number("listen backlog")).unwrap_or(5);
    let any = [SocketAddr::new(IpAddr::V6([0; 16].into()), port), SocketAddr::new(IpAddr::V4([0; 4].into()), port)];
    let family = match o.family {
        4 => Family::V4,
        6 => Family::V6,
        _ => Family::Any,
    };
    let addresses = match conf.all.some("address") {
        None => any.into_iter().filter(|address| o.family == 0 || (o.family == 4) == address.is_ipv4()).collect(),
        Some(name) => endpoints_of(&name, port, family)
            .map_err(|e| no_listener(format!("rsync: getaddrinfo: {} {port}: {}", Shown(&name), lookup_reason(&e))))?,
    };
    let options = o.sockopts.clone().unwrap_or_else(|| conf.all.text("socket options"));
    let open = |fd: OwnedFd, address: SocketAddr| -> io::Result<TcpListener> {
        socket::set(fd.as_fd(), Setting::ReuseAddress, 1)?;
        if address.is_ipv6() {
            socket::set(fd.as_fd(), Setting::OnlySix, 1)?;
        }
        daemon::socket_options(fd.as_fd(), &options, "Receiver", say);
        socket::set_local(fd.as_fd(), address)?;
        socket::set_listening(fd.as_fd(), backlog)?;
        let listener = TcpListener::from(fd);
        // A client can be gone again before it is accepted.
        listener.set_nonblocking(true).map(|()| listener)
    };
    let (mut found, mut wrong) = (Vec::new(), Vec::new());
    let mut lacking = Vec::new();
    for address in addresses {
        // A system without one of the two families is no trouble if nobody asked for that one.
        let usual = o.family == 0 && conf.all.some("address").is_none();
        let (known, listener) = match socket::create(address, socket::Kind::Stream) {
            Ok(fd) => (true, open(fd, address)),
            Err(e) => (false, Err(e)),
        };
        match listener {
            Ok(listener) => found.push(listener),
            Err(e) => {
                let lacks = usual && (!known || e.kind() == io::ErrorKind::AddrNotAvailable);
                (if lacks { &mut lacking } else { &mut wrong }).push(format!("rsync: cannot listen at {address}: {}", reason(&e)));
            }
        }
    }
    if found.is_empty() {
        wrong.append(&mut lacking);
        wrong.push(format!("unable to bind any inbound sockets on port {port}"));
        return Err(no_listener(wrong.join("\n")));
    }
    Ok((found, wrong))
}
/// The file with the number of this process. It stays locked, so that no second daemon takes it. Its folder stays open, for
/// its path may lead elsewhere at the end.
struct PidFile {
    folder: File,
    name: Vec<u8>,
    file: File,
}
impl PidFile {
    fn remove(self) {
        let entry = Entry { parent: Some(&self.folder), name: path(&self.name) };
        let own = self.file.metadata().map(Look::from);
        if own.is_ok_and(|own| entry.status().is_ok_and(|there| own.is_same(&Look::from(there)))) {
            let _ = entry.remove(false);
        }
    }
}
fn pid_file(name: &[u8]) -> Result<PidFile> {
    let wrong = |what: String| Quit::saying(11, "clientserver.c(1430)", format!("rsync: pid file {}: {what}", Shown(name)));
    let failed = |e: io::Error| wrong(reason(&e));
    let (folder, base) = Tree::split(name);
    let folder = trust::open(if folder.is_empty() { b"." } else { folder }, trust::Want::Folder).map_err(failed)?;
    let entry = Entry { parent: Some(&folder), name: path(base) };
    // The old file stays open, and so locked, until the new one is in its place.
    let old = match entry.open_write_nofollow() {
        Ok(old) => match try_lock_whole_file(old.as_fd()) {
            Ok(false) => return Err(wrong("another daemon has it".into())),
            // One that has lost its name since it was opened says nothing of who has the name now.
            Ok(true) if !old.metadata().is_ok_and(|old| entry.status().is_ok_and(|there| Look::from(old).is_same(&Look::from(there)))) => {
                return Err(wrong("another daemon has it".into()));
            }
            result => result.map(|_| Some(old)).map_err(failed)?,
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        // A link is no such file, and goes.
        Err(e) if e.raw_os_error() == Some(bu_sys::errno::ELOOP) => {
            entry.remove(false).map_err(failed)?;
            None
        }
        Err(e) => return Err(failed(e)),
    };
    let beside = trust::Fresh::beside(folder.try_clone().map_err(failed)?, base.to_vec(), 0o644);
    let (mut file, new) = beside.map_err(failed)?;
    try_lock_whole_file(file.as_fd()).map_err(failed)?;
    writeln!(file, "{}", std::process::id()).map_err(failed)?;
    if old.is_some() { new.settle() } else { new.settle_new() }.map_err(failed)?;
    Ok(PidFile { name: base.to_vec(), folder, file })
}
/// Go on in a process that no terminal and no shell knows of. The first one stays until the other says that all is well,
/// or has ended.
fn detach() -> io::Result<UnixStream> {
    let (mut here, there) = UnixStream::pair()?;
    let Fork::Parent(pid) = fork()? else {
        setsid()?;
        return Ok(there);
    };
    drop(there);
    let code = match here.read(&mut [0; 1]) {
        Ok(1) => 0,
        _ => wait(pid, true, false).ok().flatten().and_then(|(_, status)| status.code()).unwrap_or(14),
    };
    std::process::exit(code)
}
fn listen(start: &Start, conf: Conf, plain: &Say) -> Result<()> {
    let ipc = |e: io::Error| Quit::saying(14, "clientserver.c(1440)", format!("rsync: {}", reason(&e)));
    // What is needed of the system outside is opened while it can be reached.
    let null = hooks::null().map_err(ipc)?;
    let _ = (crate::time::log_stamp(), Log::system(0, Vec::new()));
    let ready = if start.detach { Some(detach().map_err(ipc)?) } else { None };
    let log = Arc::new(Say::new(&start.o));
    log.log_into(open_log(start, &conf.all, plain));
    let (listeners, wrong) = sockets(&start.o, &conf, plain)?;
    for what in wrong {
        let what = format!("{what}, and this daemon goes on without it\n");
        log.log(what.as_bytes());
        plain.error(what.as_bytes());
    }
    let held = conf.all.some("pid file").map(|name| pid_file(&name)).transpose()?;
    if let Err(what) = give_up(&conf.all) {
        held.into_iter().for_each(PidFile::remove);
        return Err(Quit::saying(1, "clientserver.c(1450)", what));
    }
    for number in [signal::SIGINT, signal::SIGTERM, signal::SIGCHLD] {
        let _ = signal::sigaction(number, Some(&Sigaction::counted()), None);
    }
    let _ = signal::sigaction(signal::SIGHUP, Some(&Sigaction::ignore()), None);
    if let Some(mut ready) = ready {
        for stream in 0..3 {
            if let Err(e) = replace(null.as_raw_fd(), stream) {
                held.into_iter().for_each(PidFile::remove);
                return Err(ipc(e));
            }
        }
        let _ = ready.write_all(b"k");
    }
    if conf.all.yes("proxy protocol") && conf.all.some("proxy protocol hosts").is_none() {
        log.log(b"\"proxy protocol\" is on and \"proxy protocol hosts\" is not set, so every connection will be refused");
    }
    log.log(format!("rsyncd version {LIKE} starting, listening on port {}", conf.all.number("port")).as_bytes());
    let far = ["daemon chroot", "daemon uid", "daemon gid"].into_iter().any(|name| conf.all.some(name).is_some());
    let held = accept(start, listeners, held, &Ready { conf, say: log }, far);
    held.into_iter().for_each(PidFile::remove);
    Ok(())
}
/// What the daemon as a whole gives up once it listens.
fn give_up(all: &Values) -> std::result::Result<(), String> {
    let (uid, gid) = (all.some("daemon uid"), all.some("daemon gid"));
    // What is not set stays as it is.
    let own = |id: u32| id.to_string().into_bytes();
    let who = match uid.is_some() || gid.is_some() {
        true => Some(identity(&uid.unwrap_or_else(|| own(bu_sys::user_ids().1)), Some(gid.clone().unwrap_or_else(|| own(bu_sys::effective_gid()))))?),
        false => None,
    };
    if let Some(root) = all.some("daemon chroot") {
        let failed = |e: io::Error| format!("rsync: daemon chroot {}: {}", Shown(&root), reason(&e));
        let folder = trust::open(&root, trust::Want::Folder).map_err(failed)?;
        bu_sys::change_directory(folder.as_fd()).and_then(|()| enter()).map_err(failed)?;
    }
    if let Some((name, uid, first, groups)) = who {
        take_identity(&name, uid, first, &if gid.is_none() { bu_sys::accounts::session::groups() } else { groups })?;
    }
    Ok(())
}
/// Make the folder where this process is its root.
fn enter() -> io::Result<()> {
    chroot(c".")?;
    std::env::set_current_dir("/")
}
/// The clients that have not yet said what they want, each with its address and an end of a pair whose other one is gone
/// once it has. Those that hold such a place without a word take none from the others.
struct Unknown {
    all: Vec<(IpAddr, UnixStream)>,
    most: usize,
    of_one: usize,
    told: Option<std::time::Instant>,
}
impl Unknown {
    fn new(all: &Values) -> Self {
        let number = |name| usize::try_from(all.number(name)).ok().filter(|n| *n > 0).unwrap_or(usize::MAX);
        // Behind a proxy they all have one address.
        let of_one = if all.yes("proxy protocol") { usize::MAX } else { number("max new connections per host") };
        Self { all: Vec::new(), most: number("max new connections"), of_one, told: None }
    }
    /// A place for a client from ADDRESS: the end that its process keeps, if there is room.
    fn place(&mut self, address: IpAddr) -> io::Result<Option<UnixStream>> {
        let fds: Vec<_> = self.all.iter().map(|(_, end)| end.as_fd()).collect();
        let mut ends = bu_sys::terminal::poll_inputs(&fds, 0).unwrap_or_default().into_iter();
        self.all.retain(|_| !ends.next().unwrap_or(false));
        // Whoever has one address of the sixth version has the whole net below it.
        let address = match address {
            IpAddr::V6(six) => IpAddr::V6((u128::from(six) >> 64 << 64).into()),
            four => four,
        };
        if self.all.len() >= self.most || self.all.iter().filter(|(one, _)| *one == address).count() >= self.of_one {
            return Ok(None);
        }
        let (here, there) = UnixStream::pair()?;
        self.all.push((address, here));
        Ok(Some(there))
    }
    /// Whether to say that one was sent away, which is said once in a second.
    fn tells(&mut self) -> bool {
        let tells = self.told.is_none_or(|told| told.elapsed() >= Duration::from_secs(1));
        if tells {
            self.told = Some(std::time::Instant::now());
        }
        tells
    }
}
/// Take the clients, one process for each, until a signal ends this one. The configuration is read again for each, but
/// for a daemon that is FAR from it, since it has given up its rights or its root. Gives HELD back.
fn accept(start: &Start, listeners: Vec<TcpListener>, held: Option<PidFile>, first: &Ready, far: bool) -> Option<PidFile> {
    let log = &first.say;
    let mut unknown = Unknown::new(&first.conf.all);
    let ends = || [signal::SIGINT, signal::SIGTERM].into_iter().any(|number| bu_sys::handlers::caught(number) > 0);
    while !ends() {
        while matches!(wait(-1, false, false), Ok(Some(_))) {}
        let fds: Vec<_> = listeners.iter().map(AsFd::as_fd).collect();
        // A signal that comes just ahead of the wait is seen after it.
        let ready = bu_sys::terminal::poll_inputs(&fds, 1000).unwrap_or_default();
        for (listener, _) in std::iter::zip(&listeners, ready).filter(|(_, ready)| *ready) {
            let (client, address) = match listener.accept() {
                Ok(found) => found,
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted) => continue,
                Err(e) => {
                    log.log(format!("rsync: a connection could not be accepted: {}", reason(&e)).as_bytes());
                    // Perhaps others end meanwhile.
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            let since = crate::time::now();
            let place = match unknown.place(address.ip()) {
                Ok(Some(place)) => place,
                refused => {
                    if unknown.tells() {
                        let why = refused.map_or_else(|e| reason(&e), |_| "too many clients have not said what they want".into());
                        log.log(format!("rsync: a connection from {} was closed: {why}", address.ip()).as_bytes());
                    }
                    continue;
                }
            };
            match fork() {
                Ok(Fork::Parent(_)) => {}
                Err(e) => log.log(format!("rsync: no process for a connection: {}", reason(&e)).as_bytes()),
                Ok(Fork::Child) => {
                    drop((listeners, held, unknown));
                    signals();
                    let _ = client.set_nonblocking(false);
                    let from = File::from(OwnedFd::from(client));
                    let Ok(to) = from.try_clone() else { std::process::exit(14) };
                    let kept = if far { Ok(first.clone()) } else { load(start) };
                    std::process::exit(connection(start, kept, Wire { to, is_socket: true }, from, Peer::new(address), Some(place), since).into());
                }
            }
        }
    }
    held
}

/// The log that VALUES ask for. If there cannot be one in a file, it is that of the system.
fn open_log(start: &Start, values: &Values, say: &Say) -> Log {
    let system = || {
        let facility = access::facility(&values.text("syslog facility")).unwrap_or(30);
        Log::system(facility, values.text("syslog tag"))
    };
    let Some(name) = start.o.log_file.clone().or_else(|| values.some("log file")) else { return system() };
    match trust::open(&name, trust::Want::Log) {
        Ok(file) => Log::File(file),
        Err(e) => {
            let text = format!("rsync: failed to open log-file {}: {}\nIgnoring \"log file\" setting.\n", Shown(&name), reason(&e));
            let mut log = system();
            log.line(text.as_bytes());
            say.error(text.as_bytes());
            log
        }
    }
}

/// What each connection begins with.
#[derive(Clone)]
struct Ready {
    conf: Conf,
    /// What leads to the log of the daemon.
    say: Arc<Say>,
}
fn as_server() -> Arc<Say> {
    let mut o = Options::default();
    o.server = true;
    Arc::new(Say::new(&o))
}
/// Read the configuration, and open the log that it names.
fn load(start: &Start) -> std::result::Result<Ready, String> {
    let conf = Conf::read(&start.config, &start.given).map_err(|what| format!("{what}\nFailed to parse config file: {}", Shown(&start.config)))?;
    let say = as_server();
    say.log_into(open_log(start, &conf.all, &say));
    Ok(Ready { conf, say })
}

/// The way back to a client.
struct Wire {
    to: File,
    is_socket: bool,
}
impl Wire {
    fn out(&self, timeout: u64, limit: Option<u64>, stop: Stop) -> io::Result<Out> {
        let file = self.to.try_clone()?;
        let to = if self.is_socket { To::own(file, true)? } else { To::File(file) };
        Ok(Out::new(to, timeout, limit, stop))
    }
}
/// The end of a connection ahead of the conversation: what the client hears behind `@ERROR: `, and what the log says.
#[derive(Default)]
struct End {
    told: String,
    logged: String,
    code: Option<u8>,
}
impl End {
    fn told(told: impl Into<String>, logged: impl Into<String>) -> Self {
        Self { told: told.into(), logged: logged.into(), code: None }
    }
    fn logged(logged: impl Into<String>) -> Self {
        Self::told("", logged)
    }
}
type Step<T> = std::result::Result<T, End>;

/// A client ahead of its conversation.
struct Door<'a> {
    start: &'a Start,
    wire: Wire,
    out: Out,
    from: In,
    say: Arc<Say>,
    peer: Peer,
    place: Place,
    /// What the log of the daemon was opened with.
    log_of: [Vec<u8>; 3],
    /// Its place among those of whom nobody knows what they want.
    unknown: Option<UnixStream>,
    /// When it has to have named its module, with all that this side does ahead of that.
    until: i64,
}
/// What says where the log is.
fn log_of(values: &Values) -> [Vec<u8>; 3] {
    ["log file", "syslog facility", "syslog tag"].map(|name| values.text(name))
}
/// Serve one client, which is here SINCE that time, and give the status.
fn connection(
    start: &Start, kept: std::result::Result<Ready, String>, wire: Wire, from: File, peer: Peer, unknown: Option<UnixStream>, since: i64,
) -> u8 {
    let (Ready { conf, say }, wrong) = match kept {
        Ok(kept) => (kept, None),
        Err(what) => {
            let say = as_server();
            say.log_into(open_log(start, &Values::default(), &say));
            what.lines().for_each(|line| say.log(line.as_bytes()));
            say.end("Receiver", &Quit::usage("", "clientserver.c(1435)"));
            (Ready { conf: Conf::default(), say }, Some(End { code: Some(1), ..End::told("the configuration of this daemon is wrong", "") }))
        }
    };
    if wire.is_socket {
        // As on the client's side: whatever is written waits for an answer, or is much.
        let _ = socket::set(from.as_fd(), Setting::NoDelay, 1);
    }
    // The clock counts whole seconds, and the first may be almost over.
    let until = since + GREETING + 1;
    let stop = Stop::at(Some(until));
    let Ok(out) = wire.out(0, None, stop.clone()) else { return 14 };
    let mut from = In::new(From::File(from), 0, stop, say.clone(), "Receiver");
    from.flushes(Some(out.clone()));
    let mut door = Door { start, wire, out, from, say, peer, place: Place::default(), log_of: log_of(&conf.all), unknown, until };
    if let Some(wrong) = wrong {
        door.hello();
        return door.refuse(&wrong);
    }
    let end = match door.greet(&conf) {
        Ok((module, version, names, early)) => match door.enter(module, version, names, &early) {
            Ok(code) => return code,
            Err(end) => end,
        },
        Err(end) => end,
    };
    door.refuse(&end)
}
impl Door<'_> {
    fn log(&self, text: &str) {
        self.say.log(text.as_bytes());
    }
    fn who(&self) -> String {
        format!("{} ({})", self.peer.name, self.peer.address)
    }
    /// Say why there will be no conversation, and wait until the client has it.
    fn refuse(&mut self, end: &End) -> u8 {
        if !end.logged.is_empty() {
            self.log(&end.logged);
        }
        if !end.told.is_empty() {
            self.out.put(|w| w.bytes(format!("@ERROR: {}\n", end.told).as_bytes()));
        }
        let _ = self.out.send();
        self.out.end();
        // What was not read would throw away what was said.
        let until = std::time::Instant::now() + Duration::from_secs(1);
        self.from.swallow(|| std::time::Instant::now() > until);
        end.code.unwrap_or(NOTHING_DONE)
    }
    /// Start the time again that the client has for its next words. The clock counts whole seconds, and the first may be almost over.
    fn wait_for(&mut self, seconds: i64) {
        self.from.renew(0, Stop::at(Some(crate::time::now() + seconds + 1)), self.say.clone(), "Receiver");
    }
    /// The next line of the client. One that is too long, or never comes, ends the connection.
    fn line(&mut self) -> Step<Vec<u8>> {
        match daemon::line(&mut self.from, LINE) {
            Ok(Some(line)) if line.len() <= LINE => Ok(line),
            Ok(_) => Err(End::default()),
            Err(quit) if quit.code == 30 => Err(End::logged(format!("daemon handshake timeout for {}", self.who()))),
            Err(_) => Err(End::default()),
        }
    }
    fn hello(&self) {
        self.out.put(|w| w.bytes(format!("@RSYNCD: {}.0 {SUMS}\n", begin::NEWEST).as_bytes()));
    }
    /// Look for the client's name if it is WANTED. The servers of names take of the client's time, and have no more than that.
    fn look_up(&mut self, wanted: bool) -> Step<()> {
        if !wanted {
            return Ok(());
        }
        let (tell, found) = std::sync::mpsc::channel();
        let mut peer = self.peer.clone();
        let thread = std::thread::Builder::new().spawn(move || {
            let wrong = peer.look_up();
            let _ = tell.send((peer, wrong));
        });
        let left = u64::try_from(self.until - crate::time::now()).unwrap_or(0);
        let late = || End::logged(format!("daemon handshake timeout for {}", self.who()));
        let (peer, wrong) = found.recv_timeout(Duration::from_secs(left)).map_err(|_| late())?;
        // Nothing else may run when this process forks, or gives up its rights.
        let _ = thread.map(std::thread::JoinHandle::join);
        self.peer = peer;
        if let Some(wrong) = wrong {
            self.log(&wrong);
        }
        Ok(())
    }
    /// Greet each other, and hear which module the client wants. Gives it with the client's version, its sums for
    /// passwords, and what --early-input sent.
    fn greet<'c>(&mut self, conf: &'c Conf) -> Step<(&'c crate::conf::Module, i32, Option<Vec<u8>>, Vec<u8>)> {
        if conf.all.yes("proxy protocol") {
            self.through_proxy(&conf.all)?;
        }
        self.look_up(conf.all.yes("reverse lookup"))?;
        self.log(&format!("connect from {}", self.who()));
        self.hello();
        let line = self.line()?;
        let (version, names) = hello(&line).map_err(|wrong| match wrong {
            Wrong::Nothing => End::told("protocol startup error", ""),
            Wrong::Lacks(what) => End::told(format!("your client omitted the {what}: {}", Shown(&line)), ""),
        })?;
        let names = names.map(<[u8]>::to_vec);
        if let Some(name) = conf.all.some("motd file") {
            // What the client prints is not what a daemon says to it.
            let mut text = Vec::new();
            let _ = trust::open(&name, trust::Want::File).map(|file| file.take(1 << 16).read_to_end(&mut text));
            let text = text.split(|b| *b == b'\n').map(|line| if line.starts_with(b"@") { [b" ", line].concat() } else { line.to_vec() });
            let text = text.collect::<Vec<_>>().join(&b'\n');
            self.out.put(|w| w.bytes(&[&text[..], b"\n"].concat()));
        }
        let mut early = None;
        let name = loop {
            let line = self.line()?;
            let Some(size) = line.strip_prefix(b"#early_input=").filter(|_| early.is_none()) else { break line };
            let size = std::str::from_utf8(size).ok().and_then(|size| size.parse::<usize>().ok()).filter(|size| (1..=EARLY).contains(size));
            let size = size.ok_or_else(|| End::told("invalid early_input length", ""))?;
            early = Some(self.from.get(|r| Ok(r.take(size)?.to_vec())).map_err(|_| End::default())?);
        };
        if name.is_empty() || name == b"#list" {
            self.log(&format!("module-list request from {}", self.who()));
            for module in conf.modules.iter().filter(|module| module.values.yes("list")) {
                let line = [format!("{:<15}\t", String::from_utf8_lossy(&module.name)).as_bytes(), &module.values.text("comment"), b"\n"].concat();
                self.out.put(|w| w.bytes(&line));
            }
            self.out.put(|w| w.bytes(b"@RSYNCD: EXIT\n"));
            return Err(End { code: Some(0), ..End::default() });
        }
        if name.starts_with(b"#") {
            return Err(End::told(format!("Unknown command '{}'", Shown(&name)), ""));
        }
        let module = conf.modules.iter().find(|module| module.name == name).ok_or_else(|| {
            let logged = format!("unknown module '{}' tried from {}", Shown(&name), self.who());
            End::told(format!("Unknown module '{}'", Shown(&name)), logged)
        })?;
        Ok((module, version, names, early.unwrap_or_default()))
    }
    /// Read whom a proxy comes for: the first or the second version of its protocol.
    fn through_proxy(&mut self, all: &Values) -> Step<()> {
        const SECOND: &[u8] = b"\r\n\r\n\0\r\nQUIT\n";
        if !access::is_proxy(all, &self.peer).map_err(End::logged)? {
            return Err(End::logged(format!("proxy protocol rejected from untrusted peer {}", self.who())));
        }
        let from = &mut self.from;
        let peer = from.get(|r| {
            let mut head = r.take(6)?.to_vec();
            if head != SECOND[..6] {
                while !head.ends_with(b"\n") && head.len() < 107 {
                    head.push(r.byte()?);
                }
                return Ok(first_form(&head));
            }
            head.extend_from_slice(r.take(10)?);
            let size = usize::from(u16::from_be_bytes([head[14], head[15]]));
            let rest = r.take(size)?.to_vec();
            Ok(if head.starts_with(SECOND) { second_form(head[12], head[13], &rest) } else { None })
        });
        match peer.ok().flatten() {
            Some(Some(address)) => self.peer = Peer::new(address),
            Some(None) => {}
            None => return Err(End::logged(format!("no header of the proxy protocol from {}", self.who()))),
        }
        Ok(())
    }

    /// Let the client into MODULE, if it may, and talk with it there.
    fn enter(&mut self, module: &crate::conf::Module, version: i32, names: Option<Vec<u8>>, early: &[u8]) -> Step<u8> {
        let (name, values) = (Shown(&module.name).to_string(), &module.values);
        if self.peer.name == access::UNSOUGHT {
            self.look_up(values.yes("reverse lookup"))?;
        }
        let who = self.who();
        hooks::describe(&module.name, &self.peer);
        let logged = format!("rsync denied on module {name} from {who}");
        let told = if values.yes("list") { format!("access denied to {name} from {who}") } else { format!("Unknown module '{name}'") };
        match access::admits(values, &self.peer) {
            Ok(true) => {}
            Ok(false) => return Err(End::told(told, logged)),
            Err(what) => return Err(End::told(told, format!("{logged}: {what}"))),
        }
        let (user, rights) = match values.some("auth users") {
            Some(_) => self.password(&name, values, version, names)?,
            None => (Vec::new(), Rights::Usual),
        };
        std::env::set_var("RSYNC_USER_NAME", bu_sys::os_str(&user));
        if self.wire.is_socket {
            self.log(&format!("rsync allowed access on module {name} from {who}"));
        }
        let count = values.number("max connections");
        let full = || End::told(format!("max connections ({count}) reached -- try again later"), format!("max connections ({count}) reached"));
        let _slot = match count {
            0 => None,
            ..=0 => return Err(full()),
            _ => Some(access::slot(&values.text("lock file"), count).map_err(|e| {
                End::told("failed to open lock file", format!("failed to open lock file {}: {}", Shown(&values.text("lock file")), reason(&e)))
            })?.ok_or_else(full)?),
        };
        let path = values.some("path").ok_or_else(|| End::told("no path setting.", format!("No path specified for module {name}")))?;
        std::env::set_var("RSYNC_MODULE_PATH", bu_sys::os_str(&path));
        values.check().map_err(|what| End::told("the configuration is wrong", what))?;
        let mut hooks = match hooks::watch(values).map_err(|what| End::told("the hooks of this module cannot be run", what))? {
            None => None,
            Some(hooks::Side::Worker(worker)) => Some(worker),
            // The connection is the other process's.
            Some(hooks::Side::Watcher(watcher)) => {
                self.out = Out::new(To::Nobody, 0, None, Stop::at(None));
                self.from = In::new(link::queue().1, 0, Stop::at(None), self.say.clone(), "");
                self.wire.to = hooks::null().map_err(|_| End::default())?;
                self.unknown = None;
                return Ok(watcher.run(&self.say));
            }
        };
        if let Some(what) = hooks::early(values, early) {
            return Err(End::told("early exec failed", what));
        }
        self.move_in(values, &path)?;
        guest::serve(Guest {
            module: module.name.clone(),
            path: values.text("path"),
            host: self.peer.name.clone().into(),
            address: self.peer.address.clone().into(),
            user,
            refused: guest::refusals(&values.text("refuse options")).map_err(|what| End::told("the configuration is wrong", what))?,
            charset: values.some("charset"),
        });
        self.out.put(|w| w.bytes(b"@RSYNCD: OK\n"));
        let _ = self.out.send();
        self.talk(values, rights, version, hooks.as_mut())
    }
    /// Ask for a password. Whatever is wrong with the answer, the client hears the same.
    fn password(&mut self, name: &str, values: &Values, version: i32, names: Option<Vec<u8>>) -> Step<(Vec<u8>, Rights)> {
        daemon::guard();
        let sum = access::sum(names.as_deref(), version, &values.text("auth digest")).ok_or_else(|| {
            let what = "your client does not support one of our daemon-auth checksums";
            End { code: Some(4), ..End::told(format!("{what}: {SUMS}"), format!("auth failed on module {name} from {}: no common digest", self.who())) }
        })?;
        let mut challenge = [0; 32];
        if !matches!(bu_sys::random_bytes(&mut challenge), Ok(32)) {
            return Err(End::told("auth failed on module ".to_owned() + name, "there are no random numbers for a challenge"));
        }
        let challenge = bu_dns::text::base64(&challenge).trim_end_matches('=').to_owned();
        self.out.put(|w| w.bytes(format!("@RSYNCD: AUTHREQD {challenge}\n").as_bytes()));
        self.wait_for(TYPING);
        let line = self.line()?;
        let failed = |rest: String| End::told(format!("auth failed on module {name}"), format!("auth failed on module {name} from {}{rest}", self.who()));
        let at = line.iter().rposition(|b| *b == b' ').ok_or_else(|| failed(": invalid challenge response".into()))?;
        let (user, answer) = (&line[..at], &line[at + 1..]);
        let rights = access::password(values, user, sum, challenge.as_bytes(), answer);
        rights.map(|rights| (user.to_vec(), rights)).map_err(|why| failed(format!(" for {}: {why}", Shown(user))))
    }

    /// Read the client's arguments, and do what they ask for.
    fn talk(&mut self, values: &Values, rights: Rights, version: i32, hooks: Option<&mut hooks::Worker>) -> Step<u8> {
        let Some(guest) = guest::get() else { return Err(End::default()) };
        let patience = u64::try_from(values.number("timeout")).unwrap_or(0);
        let limit = if patience == 0 { PATIENCE } else { PATIENCE.min(patience.cast_signed()) };
        self.wait_for(limit);
        let late = |quit: Quit| match quit.code {
            30 => End { code: Some(30), ..End::logged("[Receiver] daemon handshake timeout -- exiting") },
            _ => End { code: Some(12), ..End::logged(quit.said) },
        };
        let end = if version.min(begin::NEWEST) < 30 { b'\n' } else { 0 };
        let args = arguments(&mut self.from, end).map_err(late)?;
        // The options are quoted for a shell, and there is none.
        let first = args.iter().rposition(|arg| arg == b".").unwrap_or(args.len());
        let mut args: Vec<Vec<u8>> = args.into_iter().enumerate().map(|(n, arg)| if n < first { unquoted(&arg) } else { arg }).collect();
        let (mut o, mut result) = Options::read_guest(args.clone());
        let secluded = o.secluded == Some(true);
        if secluded {
            // With an old protocol the original says here what it says again there, behind a word that is no option.
            args.truncate(args.iter().position(|arg| !arg.starts_with(b"-")).unwrap_or(args.len()));
            let mut rest = arguments(&mut self.from, 0).map_err(late)?;
            rest.drain(..rest.len().min(1));
            // They come in the character set of the connection, if the client wants one.
            let mut all = Options::read_guest([args.clone(), rest.clone()].concat()).0;
            all.iconv = all.iconv.and(guest.charset.clone());
            if begin::convert(&mut all).is_ok() {
                rest = rest.into_iter().map(|arg| crate::convert::here(begin::named(&all), arg)).collect();
            }
            args.extend(rest);
            (o, result) = Options::read_guest(args.clone());
        }
        self.unknown = None;
        let mut trouble = result.err();
        let mut paths = std::mem::take(&mut o.paths);
        // The first one says only that no option follows.
        if paths.first().is_some_and(|path| path == b".") {
            paths.remove(0);
        }
        let request = paths.join(&b' ');
        let user = if guest.user.is_empty() { String::new() } else { format!("{}@", Shown(&guest.user)) };
        let say = self.settle(&mut o, values);
        say.log(format!("rsync {} {} from {user}{}", if o.sender { "on" } else { "to" }, Shown(&request), self.who()).as_bytes());
        // One argument can be several paths, and all of them begin with the name of the module.
        let whole = |path: &Vec<u8>| vec![path.clone()];
        let apart = |path: &Vec<u8>| daemon::apart(path, &guest.module).into_iter().map(<[u8]>::to_vec).collect();
        let paths: Vec<Vec<u8>> = paths.iter().flat_map(|path| if o.sender && !secluded { apart(path) } else { whole(path) }).collect();
        if let Some(other) = paths.iter().find(|path| within(path, &guest.module).is_none()) {
            trouble.get_or_insert(Quit::saying(4, REFUSED, format!("rsync: {} is not in the module {}", Shown(other), Shown(&guest.module))));
        }
        let paths: Vec<Vec<u8>> = paths.iter().map(|path| in_module(path, &guest.module)).collect();
        o.paths = [b".".to_vec()].into_iter().chain(paths).collect();
        if let Some(hooks) = hooks {
            let options = args.iter().take_while(|arg| *arg != b".").cloned();
            let words = options.chain(o.paths.iter().cloned()).collect::<Vec<_>>();
            if let Err(what) = hooks.ask(&request, &words) {
                trouble.get_or_insert(Quit::saying(4, REFUSED, what));
            }
        }
        let read_only = match rights {
            Rights::Usual => values.yes("read only"),
            Rights::ReadOnly => true,
            Rights::ReadWrite => false,
        };
        trouble = trouble.or_else(|| forbidden(&o, read_only, values.yes("write only")));

        let stop = Stop::at(o.until);
        let out = self.wire.out(o.timeout, o.bwlimit, stop.clone()).map_err(|e| End::logged(reason(&e)))?;
        let role = if o.sender { "sender" } else { "Receiver" };
        let from = &mut self.from;
        from.renew(o.timeout, stop.clone(), say.clone(), role);
        from.restart();
        let mut protocol = 0;
        let known = Known { version, patience, trouble };
        let result = crate::talk(o, Some(known), &out, from, &say, &stop, &mut protocol);
        Ok(crate::end(result, role, &out, from, &say, protocol, false))
    }
    /// Change the options as the module wants them, and open its log.
    fn settle(&mut self, o: &mut Options, values: &Values) -> Arc<Say> {
        let start = &self.start.o;
        let least = |a: u64, b: u64| if a == 0 || b == 0 { a.max(b) } else { a.min(b) };
        o.timeout = least(o.timeout, u64::try_from(values.number("timeout")).unwrap_or(0));
        o.bwlimit = Some(least(o.bwlimit.unwrap_or(0), start.bwlimit.unwrap_or(0))).filter(|limit| *limit > 0);
        o.most = least(o.most, MOST_MEMORY).min(MOST_MEMORY);
        let verbose = u8::try_from(values.number("max verbosity").clamp(0, 255)).unwrap_or(0);
        o.verbose = o.verbose.min(verbose);
        o.info.cap(verbose);
        o.debug.cap(verbose);
        // Only so does the client's status say that something is missing.
        o.errors = Errors::Client;
        if o.iconv.is_some() {
            o.iconv.clone_from(&guest::get().and_then(|guest| guest.charset.clone()));
        }
        if values.yes("fake super") {
            (o.fake_super, o.super_user) = (true, None);
        }
        o.reads_unseen = values.maybe("open noatime").unwrap_or(o.reads_unseen);
        o.munge_links = self.place.munges;
        o.tame_links = !o.munge_links && !self.place.rooted;
        o.ignore_errors |= values.yes("ignore errors");
        o.only_readable = values.yes("ignore nonreadable");
        let modes = values.modes(if o.sender { "outgoing chmod" } else { "incoming chmod" });
        // What the module does to what it gives comes ahead of what the client wants.
        if o.sender { o.chmod.behind(modes) } else { o.incoming = modes }
        if values.text("dont compress").split(u8::is_ascii_whitespace).any(|word| word == b"*") && o.compress > 0 && o.compress_level != Some(0) {
            o.compress_level = Some(1);
        }
        o.temp_dir = o.temp_dir.take().or_else(|| values.some("temp dir")).filter(|_| !o.sender);
        o.log_format = Some(match (&start.log_format, values.yes("transfer logging")) {
            (Some(format), _) => format.clone(),
            (None, true) => values.text("log format"),
            (None, false) => Vec::new(),
        });
        let say = Say::new(o);
        if let Some(log) = self.place.log.take() {
            say.log_into(log);
        }
        let say = Arc::new(say);
        wall::tells(say.clone());
        say
    }
}

/// The arguments of a client: texts that END closes, up to an empty one.
fn arguments(from: &mut In, end: u8) -> Result<Vec<Vec<u8>>> {
    if end == 0 {
        return begin::until_empty(from, MOST, "an argument that is too long");
    }
    let (mut args, mut size) = (Vec::new(), 0);
    loop {
        let line = daemon::line(from, 1 << 16)?.unwrap_or_default();
        size += line.len() + 32;
        if line.len() > 1 << 16 || size > MOST || line.contains(&0) {
            return Err(Quit::saying(12, "io.c(1500)", "an argument of the client is too long, or no text"));
        }
        if line.is_empty() {
            return Ok(args);
        }
        args.push(line);
    }
}
/// ARG without what a client has put in it for a shell.
fn unquoted(arg: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(arg.len());
    let mut bytes = arg.iter();
    while let Some(b) = bytes.next() {
        out.extend(if *b == b'\\' { bytes.next() } else { Some(b) });
    }
    out
}
/// PATH without the name of the MODULE, which stands ahead of each.
fn within<'a>(path: &'a [u8], module: &[u8]) -> Option<&'a [u8]> {
    path.strip_prefix(module).filter(|rest| matches!(rest.first(), None | Some(b'/')))
}
fn in_module(path: &[u8], module: &[u8]) -> Vec<u8> {
    source::inside(within(path, module).unwrap_or(path))
}
/// What the module does not allow.
fn forbidden(o: &Options, read_only: bool, write_only: bool) -> Option<Quit> {
    match () {
        () if !o.sender && read_only => Some(Quit::usage("ERROR: module is read only", "main.c(1185)")),
        () if o.sender && write_only => Some(Quit::usage("ERROR: module is write only", "main.c(951)")),
        () if o.sender && read_only && o.remove_source => {
            Some(Quit::usage("ERROR: --remove-source-files cannot be used with a read-only module", "main.c(957)"))
        }
        () => None,
    }
}

/// For whom a proxy comes: nobody whom it can name, or an address. None is no header.
type For = Option<Option<SocketAddr>>;
/// `PROXY TCP4 FROM TO PORT PORT`, or `PROXY UNKNOWN` and whatever.
fn first_form(line: &[u8]) -> For {
    let line = std::str::from_utf8(line.strip_suffix(b"\r\n")?).ok()?;
    let words: Vec<&str> = line.split(' ').collect();
    let port = |text: &str| Some(text).filter(|text| text.bytes().all(|b| b.is_ascii_digit())).and_then(|text| text.parse::<u16>().ok());
    match words[..] {
        ["PROXY", "UNKNOWN", ..] => Some(None),
        ["PROXY", kind @ ("TCP4" | "TCP6"), from, to, from_port, to_port] => {
            let (from, to): (IpAddr, IpAddr) = (from.parse().ok()?, to.parse().ok()?);
            port(to_port)?;
            let fits = [from, to].iter().all(|ip| ip.is_ipv4() == (kind == "TCP4"));
            fits.then_some(Some(SocketAddr::new(from, port(from_port)?)))
        }
        _ => None,
    }
}
/// The second version in bytes: its number and command, the family, and the addresses with what may follow them.
fn second_form(what: u8, family: u8, rest: &[u8]) -> For {
    let port = |at: usize| Some(u16::from_be_bytes(rest.get(at..at + 2)?.try_into().ok()?));
    match (what, family) {
        (0x20, _) => Some(None),
        (0x21, 0x11) => Some(Some(SocketAddr::new(IpAddr::from(<[u8; 4]>::try_from(rest.get(..4)?).ok()?), port(8)?))),
        (0x21, 0x21) => Some(Some(SocketAddr::new(IpAddr::from(<[u8; 16]>::try_from(rest.get(..16)?).ok()?), port(32)?))),
        (0x21, _) => Some(None),
        _ => None,
    }
}

/// The name, the user, the group, and all groups that UID and GID stand for, or nobody and nobody's.
fn identity(uid: &[u8], gid: Option<Vec<u8>>) -> std::result::Result<(String, u32, u32, Vec<u32>), String> {
    let number = |text: &[u8]| std::str::from_utf8(text).ok().filter(|text| text.bytes().all(|b| b.is_ascii_digit())).and_then(|text| text.parse::<u32>().ok());
    let wrong = |what: &str, name: &[u8]| format!("invalid {what} {}", Shown(name));
    let known = database::named_user(uid).map_err(|_| wrong("uid", uid))?;
    let uid = known.as_ref().map(|user| user.uid).or_else(|| number(uid)).filter(|uid| *uid != u32::MAX).ok_or_else(|| wrong("uid", uid))?;
    let mut groups = Vec::new();
    match &gid {
        None => {
            let nobody = [&b"nobody"[..], b"nogroup"].into_iter().find_map(database::group).map(|group| group.gid);
            groups.push(nobody.or_else(|| database::user(b"nobody").map(|user| user.gid)).ok_or_else(|| wrong("gid", b"nobody"))?);
        }
        Some(gid) => {
            for (n, name) in list(gid).into_iter().enumerate() {
                if name == b"*" && n == 0 {
                    let user = known.clone().or_else(|| database::user_by_id(uid)).ok_or_else(|| wrong("gid", name))?;
                    groups.push(user.gid);
                    groups.extend(user.group_ids());
                    continue;
                }
                let id = database::group(name).map(|group| group.gid).or_else(|| number(name)).filter(|gid| *gid != u32::MAX);
                groups.push(id.ok_or_else(|| wrong("gid", name))?);
            }
        }
    }
    let first = *groups.first().ok_or_else(|| wrong("gid", b""))?;
    let mut seen = std::collections::HashSet::new();
    groups.retain(|gid| seen.insert(*gid));
    let name = known.map_or_else(|| uid.to_string(), |user| String::from_utf8_lossy(&user.name).into_owned());
    Ok((name, uid, first, groups))
}

/// What of a module's configuration a later step needs, once this process is in it.
#[derive(Default)]
struct Place {
    log: Option<Log>,
    /// Whether the system holds this process in the module's folder.
    rooted: bool,
    munges: bool,
}
impl Door<'_> {
    /// Go into the folder PATH of a module, and give up all rights that nobody needs there. What is outside of it, the
    /// logs and files with rules, is opened first.
    fn move_in(&mut self, values: &Values, path: &[u8]) -> Step<()> {
        let is_root = bu_sys::user_ids().1 == 0;
        let who = if is_root {
            let uid = values.some("uid").unwrap_or_else(|| b"nobody".to_vec());
            Some(identity(&uid, values.some("gid")).map_err(|what| End { code: Some(5), ..End::told(what.clone(), what.replacen('i', "I", 1)) })?)
        } else {
            None
        };
        let broken = |quit: Quit| End::told("the configuration is wrong", quit.said);
        let mut rules = Rules::default();
        rules.add_all(&values.text("filter"), Way::Filter).map_err(broken)?;
        for (name, way) in [("include", Way::Include), ("exclude", Way::Exclude)] {
            if let Some(file) = values.some(&format!("{name} from")) {
                rules.file(&file, way, false).map_err(broken)?;
            }
            rules.add_all(&values.text(name), way).map_err(broken)?;
        }
        // Whatever a line of the log needs is read while it is still in reach.
        let _ = crate::time::log_stamp();
        let same = self.start.o.log_file.is_some() || log_of(values) == self.log_of;
        let log = self.say.its_log().filter(|_| same).unwrap_or_else(|| open_log(self.start, values, &self.say));
        if values.yes("insecure links") {
            trust::INSECURE.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let failed = |what: &str, path: &[u8], e: &io::Error| End::told(format!("{what} failed"), format!("rsync: [Receiver] {what} {} failed: {}", Shown(path), reason(e)));
        let within = path.windows(3).position(|part| part == b"/./");
        let wanted = values.maybe("use chroot").or(within.map(|_| true));
        // Where only numbers count, nobody is asked for a name.
        let converter = values.some("name converter").filter(|_| values.maybe("numeric ids") != Some(true));
        // Each path is looked up once. From then on its folder is held, whatever the path would lead to later.
        let whole = source::absolute(path);
        let (outer, inner) = match within.filter(|_| wanted != Some(false)) {
            Some(at) => (&path[..at.max(1)], path[at + 3..].iter().position(|b| *b != b'/').map_or(&b""[..], |more| &path[at + 3 + more..])),
            None => (path, &b""[..]),
        };
        let mut top = trust::open(outer, trust::Want::Folder).map_err(|e| failed("chdir", outer, &e))?;
        // The program is one of the system outside, and its path can begin where the daemon is.
        if let Some(program) = &converter {
            self.convert_names(program)?;
        }
        bu_sys::change_directory(top.as_fd()).map_err(|e| failed("chdir", outer, &e))?;
        let mut jailed = false;
        if wanted != Some(false) {
            match enter() {
                Ok(()) => jailed = true,
                Err(e) if wanted == Some(true) => return Err(failed("chroot", outer, &e)),
                Err(e) if is_root => self.log(&format!("rsync: [Receiver] chroot {} failed: {}, and the module goes on without it", Shown(outer), reason(&e))),
                Err(_) => {}
            }
        }
        if !inner.is_empty() {
            top = trust::open(inner, trust::Want::Folder).map_err(|e| failed("chdir", inner, &e))?;
        }
        let rooted = jailed && source::absolute(&[b"/", inner].concat()) == b"/";
        if values.maybe("numeric ids").unwrap_or(jailed && converter.is_none()) {
            ids::look_up_by(ids::Lookup::None);
        }
        let munges = values.maybe("munge symlinks").unwrap_or(!rooted);
        if munges && std::fs::metadata("/rsyncd-munged").is_ok_and(|it| it.is_dir()) {
            let logged = "Symlink munging is unsafe when a /rsyncd-munged directory exists.";
            return Err(End { code: Some(4), ..End::told("daemon security issue -- contact admin", logged) });
        }
        if let Some((name, uid, gid, groups)) = who {
            take_identity(&name, uid, gid, &groups).map_err(|what| End::told("this module cannot be served", format!("the rights of the daemon could not be given up: {what}")))?;
        }
        bu_sys::change_directory(top.as_fd()).map_err(|e| failed("chdir", path, &e))?;
        wall::build(top, rooted, rules, if jailed { source::absolute(&[b"/", inner].concat()) } else { whole });
        say::rooted(rooted);
        self.place = Place { log: Some(log), rooted, munges };
        Ok(())
    }
    /// Start the program that knows the names of users and groups.
    fn convert_names(&self, program: &[u8]) -> Step<()> {
        let failed = |what: String| End::told("name-converter exec failed", format!("rsync: the name converter cannot be started: {what}"));
        let command = hooks::command(program).map_err(failed)?;
        let (to, from) = hooks::converter(&command).map_err(|e| failed(reason(&e)))?;
        ids::look_up_by(ids::Lookup::Program(std::sync::Mutex::new((to, io::BufReader::new(from)))));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_a_proxy_says() {
        let four = "10.0.0.1:99".parse().unwrap();
        for (line, wanted) in [
            ("PROXY TCP4 10.0.0.1 10.0.0.2 99 873\r\n", Some(Some(four))), ("PROXY UNKNOWN a b\r\n", Some(None)), ("PROXY UNKNOWN\r\n", Some(None)),
            ("PROXY TCP6 10.0.0.1 10.0.0.2 99 873\r\n", None), ("PROXY TCP4 10.0.0.1 10.0.0.2 +9 873\r\n", None), ("PROXY TCP4 10.0.0.1 10.0.0.2 99 873\n", None),
            ("PROXY TCP4 10.0.0.1 10.0.0.2 99\r\n", None), ("PROXY TCP6 ::1 ::2 1 2\r\n", Some(Some("[::1]:1".parse().unwrap()))),
        ] {
            assert_eq!(first_form(line.as_bytes()), wanted, "{line}");
        }
        let rest = [10, 0, 0, 1, 10, 0, 0, 2, 0, 99, 3, 105, 1, 0, 0];
        assert_eq!(second_form(0x21, 0x11, &rest), Some(Some(four)));
        assert_eq!(second_form(0x21, 0x11, &rest[..9]), None);
        assert_eq!(second_form(0x21, 0x21, &rest), None);
        assert_eq!((second_form(0x20, 0, &[]), second_form(0x21, 0x31, &[]), second_form(0x11, 0x11, &rest)), (Some(None), Some(None), None));
    }
    #[test]
    fn arguments_are_for_a_shell_and_a_module() {
        assert_eq!(unquoted(br"--temp\-dir=a\ b\\c\"), br"--temp-dir=a b\c");
        for (path, wanted) in [("m/a/b", "a/b"), ("m", "."), ("m/", "."), ("mm/a", "mm/a"), ("m/../../a", "a"), ("m/a/", "a/")] {
            assert_eq!(in_module(path.as_bytes(), b"m"), wanted.as_bytes(), "{path}");
        }
    }
    #[test]
    fn only_an_option_asks_for_a_daemon() {
        let words = |args: &str| args.split(' ').map(|arg| arg.as_bytes().to_vec()).collect::<Vec<_>>();
        for (args, is) in [
            ("--server --daemon .", true), ("-v a --daemon", true), ("--config=x --daemon", true), ("-- --daemon", false), ("--exclude --daemon a b", false),
            ("-e --daemon a b", false),
        ] {
            assert_eq!(Options::read(words(args).into_iter()).unwrap().daemon, is, "{args}");
        }
        let start = read(words("-v4 --daemon -vMport=9 -M address=x --no-detach -- --bogus")).unwrap().unwrap();
        assert_eq!((start.o.verbose, start.o.family, start.detach, start.given), (2, 4, false, words("port=9 address=x")));
        for wrong in ["--daemon -r", "--daemon . --sender", "--config=x", "--daemon --port --config=x", "--daemon -M"] {
            assert!(read(words(wrong)).is_err(), "{wrong}");
        }
    }
}
