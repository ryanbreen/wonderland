//! The mail server as a process: it waits for clients, gives each a process of its own without
//! the rights of root, and delivers what they leave in the queue.
use crate::{
    address, exchange,
    filter::{self, Filters},
    link::{Link, Own},
    logins::{self, Guard, Logins, Past},
    options::{Options, Run},
    policy::{literal, Peer, Policy},
    queue::{Queue, SERVER},
    rights,
    rules::{Port, Rules},
    sasl::Way,
    said,
    session::{self, Ends, House},
    settings::Settings,
    Service,
};
use bu_sys::{
    accounts::{self, User},
    shell::{self, Fork},
};
use bu_tls::{server::Site, Identity};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::{self, PipeReader, PipeWriter, Read, Write},
    net::{IpAddr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::MetadataExt,
    },
    path::{Path, PathBuf},
    process::exit,
    rc::Rc,
    time::{Duration, Instant},
};

/// How many processes deliver at once, and how many messages each of them takes.
const RUNNERS: usize = 10;
const SHARE: usize = 20;
/// How many messages may wait for one of them by name. The rest waits for a run of the queue.
const WAITING: usize = 10_000;
/// After how many wrong logins an address has to wait, for how long at first, which each further one
/// doubles, and at most, when all of them are forgotten too.
const WRONG: u32 = 10;
const FIRST: Duration = Duration::from_secs(60);
const LAST: Duration = Duration::from_secs(3600);
/// Of how many addresses the server knows that.
const KNOWN: usize = 10_000;
/// How long it remembers that a name logged in from an address, how many such pairs it knows, and how
/// many of them for one name.
const MONTH: Duration = Duration::from_secs(30 * 24 * 3600);
const PAIRS: usize = 10_000;
const PLACES: usize = 100;

fn log(tag: &str, text: &str) {
    let tag = format!("{tag}[{}]", std::process::id());
    let _ = bu_syslog::local(22, tag.as_bytes(), text.as_bytes());
}

/// The options of the server, from the configuration and the command line.
fn rules(set: &Options) -> io::Result<Rules> {
    let settings = Settings::read(set.settings.as_deref())?;
    match settings.wrong {
        Some(why) => Err(said(why, 78)),
        None => {
            let rules = settings.rules_with(set)?;
            rules.check().map_err(|why| said(why, 78))?;
            Ok(rules)
        }
    }
}

/// The certificate of the server, if it has one.
fn identity(rules: &Rules) -> io::Result<Option<Rc<Own>>> {
    let (certificate, key) = match (&rules.certificate, &rules.key) {
        (Some(certificate), Some(key)) => (certificate, key),
        (None, None) => return Ok(None),
        _ => return Err(said("ServerCertFile and ServerKeyFile need each other", 78)),
    };
    let read = |path: &Path| fs::read(path).map_err(|e| address::named(path, &e));
    let own = Identity::read(&read(certificate)?, &read(key)?)
        .map_err(|e| said(format!("{}: {e}", key.display()), 78))?;
    Ok(Some(Rc::new(Own(Rc::new(Site::new(vec![(Rc::new(own), None)]))))))
}

/// Take the ports.
fn open(rules: &Rules) -> io::Result<Vec<(TcpListener, Port)>> {
    let mut doors = rules.doors();
    // On some systems, all addresses of IPv6 include those of IPv4.
    doors.sort_by_key(|port| port.address.is_ipv4());
    let mut found: Vec<(TcpListener, Port)> = Vec::new();
    for port in doors {
        let place = SocketAddr::new(port.address, port.number);
        let covered = |e: &io::Error| {
            e.kind() == io::ErrorKind::AddrInUse
                && port.address.is_unspecified()
                && found.iter().any(|(_, other)| {
                    other.address.is_unspecified() && other.number == port.number && other.tls == port.tls
                })
        };
        match TcpListener::bind(place) {
            Ok(door) => {
                door.set_nonblocking(true)?;
                found.push((door, port));
            }
            Err(e) if covered(&e) || port.optional => {}
            Err(e) => {
                let text = format!("{} on {place}: {}", port.name, bu_diag::file_error(&e));
                return Err(said(text, 69));
            }
        }
    }
    if found.is_empty() {
        return Err(said("no port to wait at", 69));
    }
    Ok(found)
}

/// The queue of the server, unless the command line names another.
fn queue(set: &Options) -> Queue {
    let directory = set.queue.clone();
    Queue {
        directory: directory.unwrap_or_else(|| SERVER.into()),
    }
}

/// Whose rights the process of a client has: those of the owner of the queue, or of the user that
/// receives mail if root owns it.
fn owner(queue: &Queue) -> io::Result<User> {
    let uid = fs::metadata(&queue.directory)?.uid();
    let own = Some(uid).filter(|&uid| uid != 0).and_then(accounts::user_by_id);
    let nobody = || io::Error::other("there is no user named mail or nobody to receive mail");
    own.or_else(rights::usual).ok_or_else(nobody)
}
fn receiver(queue: &Queue) -> io::Result<()> {
    if bu_sys::user_ids().1 != 0 {
        return Ok(());
    }
    rights::become_user(&owner(queue)?)
}

/// Another process of this one, and the pipe that ends with it.
struct Child {
    pid: i32,
    pipe: PipeReader,
    /// A client's address, or none for one that delivers.
    ip: Option<IpAddr>,
    /// The part of a line that came.
    rest: Vec<u8>,
    /// Whether the pipe is over.
    over: bool,
    /// How many wrong logins it told of, and whose worked.
    wrong: u32,
    good: Option<String>,
}

/// Do something in a process of its own, which gets the other end of a pipe.
fn start(ip: Option<IpAddr>, what: impl FnOnce(PipeWriter)) -> io::Result<Child> {
    let (pipe, end) = io::pipe()?;
    // Nothing is left here that the other process would write a second time.
    bu_sys::stdout().flush()?;
    match shell::fork()? {
        Fork::Child => {
            drop(pipe);
            what(end);
            exit(0);
        }
        Fork::Parent(pid) => Ok(Child {
            pid,
            pipe,
            ip,
            rest: Vec::new(),
            over: false,
            wrong: 0,
            good: None,
        }),
    }
}

impl Child {
    /// The messages that it put into the queue.
    fn read(&mut self, ids: &mut Vec<String>) {
        let mut part = [0; 4096];
        match self.pipe.read(&mut part) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Ok(0) | Err(_) => self.over = true,
            Ok(size) => {
                self.rest.extend_from_slice(&part[..size]);
                while let Some(end) = self.rest.iter().position(|&b| b == b'\n') {
                    let line: Vec<u8> = self.rest.drain(..=end).collect();
                    let id = &line[..end];
                    self.wrong += u32::from(line == logins::MARK);
                    if let Some(name) = id.strip_prefix(&[logins::GOOD]) {
                        self.good = String::from_utf8(name.to_vec()).ok();
                    }
                    if (1..=32).contains(&id.len()) && id.iter().all(u8::is_ascii_alphanumeric) {
                        ids.push(String::from_utf8_lossy(id).into_owned());
                    }
                }
                // No line has such a length.
                if self.rest.len() > 2 * logins::NAME {
                    self.rest.clear();
                }
            }
        }
    }
    /// Whether it ended.
    fn is_gone(&self) -> bool {
        self.over
            && match shell::wait(self.pid, false, false) {
                Ok(None) => false,
                Err(e) => e.kind() != io::ErrorKind::Interrupted,
                Ok(Some(_)) => true,
            }
    }
}

/// Deliver these messages, or all that wait. Whoever runs all of them also passes on what the
/// users of this host queued while no server took it.
fn deliver(set: &Options, ids: &[String], all: bool) {
    let service = match Service::server(set) {
        Ok(service) => service,
        Err(e) => return log(&set.tag, &format!("the queue waits: {}", bu_diag::file_error(&e))),
    };
    for id in ids {
        service.one(id, false);
    }
    service.close();
    if all {
        let run = Run::default();
        if let Err(e) = service.run(&run) {
            log(&set.tag, &format!("the queue waits: {}", bu_diag::file_error(&e)));
        }
        if set.queue.is_none() {
            let _ = Service::new(set).and_then(|service| service.run(&run));
        }
    }
}

/// Go on in the background, without the terminal and the folder of the caller.
fn detach() -> io::Result<()> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    if let Fork::Parent(_) = shell::fork()? {
        exit(0);
    }
    bu_sys::process::setsid()?;
    for number in 0..3 {
        bu_sys::launch::redirect(&null.as_fd(), number)?;
    }
    std::env::set_current_dir("/")
}

/// Write the number of this process where others look for it.
fn note(path: &Path) -> io::Result<()> {
    let part = PathBuf::from(format!("{}.new", path.display()));
    let _ = fs::remove_file(&part);
    let mut file = File::options().write(true).create_new(true).open(&part)?;
    let words: Vec<_> = std::env::args().collect();
    writeln!(file, "{}\n{}", std::process::id(), words.join(" "))?;
    fs::rename(part, path)
}

/// Run the server. `front` keeps it in the foreground.
pub fn run(set: &Options, front: bool) -> io::Result<u8> {
    let rules = rules(set)?;
    identity(&rules)?;
    if !rules.ways.is_empty() {
        let people = Settings::read(set.settings.as_deref())?.people;
        Logins::read(people.as_deref(), Vec::new()).map_err(|why| said(why, 78))?;
    }
    let root = bu_sys::user_ids().1 == 0;
    let queue = queue(set);
    queue.prepare(true).map_err(|e| address::named(&queue.directory, &e))?;
    if root {
        owner(&queue)
            .and_then(|user| rights::may_fill(&user, &queue.directory))
            .map_err(|e| address::named(&queue.directory, &e))?;
    }
    Service::server(set)?;
    let doors = open(&rules)?;
    if !front {
        detach()?;
    }
    if root {
        if let Err(e) = note(&rules.pid) {
            log(&set.tag, &address::named(&rules.pid, &e).to_string());
        }
    }
    log(&set.tag, "the mail server starts");
    Server {
        set,
        rules,
        doors,
        children: Vec::new(),
        ids: VecDeque::new(),
        marks: Marks::default(),
        seed: Vec::new(),
        // What waits from before gets its chance at once.
        all: true,
    }
    .work()
}

struct Server<'a> {
    set: &'a Options,
    rules: Rules,
    doors: Vec<(TcpListener, Port)>,
    children: Vec<Child>,
    /// The messages that nobody delivers yet.
    ids: VecDeque<String>,
    marks: Marks,
    /// The secret for the logins, once there are some.
    seed: Vec<u8>,
    /// Whether the whole queue is to be run.
    all: bool,
}

impl Server<'_> {
    fn work(mut self) -> io::Result<u8> {
        self.sow();
        let every = self.set.run.as_ref().and_then(|run| run.every);
        let mut next = every.map(|every| Instant::now() + every);
        // The clients of this second.
        let (mut second, mut came) = (Instant::now(), 0);
        let mut running = None;
        loop {
            let now = Instant::now();
            if next.is_some_and(|next| next <= now) {
                self.all = true;
                next = every.map(|every| now + every);
            }
            self.runners(&mut running);
            if now.duration_since(second) >= Duration::from_secs(1) {
                (second, came) = (now, 0);
            }
            let full = self.rules.rate > 0 && came >= self.rules.rate;
            let mut wait = next.map(|next| next.saturating_duration_since(now));
            if full || self.children.iter().any(|child| child.over) {
                let short = Duration::from_millis(if full { 1000 } else { 200 });
                wait = Some(wait.map_or(short, |wait| wait.min(short)));
            }
            let wait = wait.map_or(-1, |wait| i32::try_from(wait.as_millis() + 1).unwrap_or(i32::MAX));
            let open = if full { 0 } else { self.doors.len() };
            let ready = {
                let doors = self.doors[..open].iter().map(|(door, _)| door.as_fd());
                let pipes = self.children.iter().filter(|child| !child.over).map(|child| child.pipe.as_fd());
                let all: Vec<BorrowedFd<'_>> = doors.chain(pipes).collect();
                match bu_sys::terminal::poll_inputs(&all, wait) {
                    Ok(ready) => ready,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            };
            let mut ids = Vec::new();
            let talking = self.children.iter_mut().filter(|child| !child.over);
            for (child, ready) in talking.zip(&ready[open..]) {
                if *ready {
                    child.read(&mut ids);
                }
            }
            for child in &mut self.children {
                let (wrong, good) = (std::mem::take(&mut child.wrong), std::mem::take(&mut child.good));
                // This host's own programs log in for many users.
                if let Some(ip) = child.ip.filter(|ip| !ip.is_loopback() && (wrong > 0 || good.is_some())) {
                    self.marks.note(ip, wrong, good, Instant::now());
                }
            }
            self.children.retain(|child| {
                let gone = child.is_gone();
                if gone && running == Some(child.pid) {
                    running = None;
                }
                !gone
            });
            for id in ids {
                if self.ids.len() < WAITING {
                    self.ids.push_back(id);
                } else {
                    self.all = true;
                }
            }
            for at in (0..open).filter(|&at| ready[at]) {
                match self.doors[at].0.accept() {
                    Ok((client, from)) => {
                        came += 1;
                        self.welcome(at, client, from.ip().to_canonical());
                    }
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted) => {}
                    Err(e) => {
                        log(&self.set.tag, &format!("no connection: {}", bu_diag::file_error(&e)));
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
        }
    }

    /// Start processes that deliver, while there is something to do for them.
    fn runners(&mut self, running: &mut Option<i32>) {
        let busy = self.children.iter().filter(|child| child.ip.is_none()).count();
        for _ in busy..RUNNERS {
            let all = self.all && running.is_none();
            if self.ids.is_empty() && !all {
                return;
            }
            let share = self.ids.len().min(SHARE);
            let ids: Vec<_> = self.ids.drain(..share).collect();
            let set = self.set;
            let child = start(None, |_end| {
                self.leave();
                deliver(set, &ids, all);
            });
            match child {
                Ok(child) => {
                    if all {
                        *running = Some(child.pid);
                        self.all = false;
                    }
                    self.children.push(child);
                }
                Err(e) => {
                    log(&self.set.tag, &format!("the queue waits: {}", bu_diag::file_error(&e)));
                    self.all = true;
                    std::thread::sleep(Duration::from_millis(200));
                    return;
                }
            }
        }
    }

    /// Let go of what belongs to the server, in another process.
    fn leave(&mut self) {
        self.doors.clear();
        self.children.clear();
    }

    /// Get the secret for the logins, if there are any and it is not there yet. It stays the same for
    /// all clients of this server, whatever becomes of its file.
    fn sow(&mut self) {
        if !self.seed.is_empty() {
            return;
        }
        let Ok(settings) = Settings::read(self.set.settings.as_deref()) else {
            return;
        };
        if settings.rules_with(self.set).is_ok_and(|rules| !rules.ways.is_empty()) {
            self.seed = Logins::seed(settings.people.as_deref(), &|text| log(&self.set.tag, text));
        }
    }

    /// Give a client its process, or tell it to come back later.
    fn welcome(&mut self, at: usize, client: TcpStream, ip: IpAddr) {
        let guests = self.children.iter().filter_map(|child| child.ip);
        let (all, own) = guests.fold((0, 0), |(all, own), other| (all + 1, own + usize::from(other == ip)));
        let refuse = |client: TcpStream, why: &str| {
            let _ = client.set_nonblocking(true);
            let _ = (&client).write_all(format!("421 4.3.2 {why}, try again later\r\n").as_bytes());
        };
        let own_limit = if ip.is_loopback() { usize::MAX } else { self.rules.each };
        if all >= self.rules.children || own >= own_limit {
            log(&self.set.tag, &format!("too many connections, the last from {}", literal(ip)));
            return refuse(client, "Too many connections");
        }
        let (set, port) = (self.set, self.doors[at].1.clone());
        if port.logins {
            self.sow();
        }
        let past = self.marks.past(ip, Instant::now());
        let spare = client.try_clone();
        let child = start(Some(ip), |end| {
            self.leave();
            let seed = std::mem::take(&mut self.seed);
            if let Err(e) = guest(set, &port, &client, ip, (past, seed), end) {
                log(&set.tag, &format!("no service for {}: {}", literal(ip), bu_diag::file_error(&e)));
                refuse(client, "Service not available");
            }
        });
        match child {
            Ok(child) => self.children.push(child),
            Err(e) => {
                log(&set.tag, &format!("no process for a client: {}", bu_diag::file_error(&e)));
                if let Ok(client) = spare {
                    refuse(client, "Service not available");
                }
            }
        }
    }
}

/// What the server remembers of each address, or of its network with IPv6.
#[derive(Default)]
struct Marks {
    /// The wrong logins, and when the last one came.
    wrong: BTreeMap<IpAddr, (u32, Instant)>,
    /// Who has logged in there, and when last. Nobody else there can keep them out.
    names: BTreeMap<(IpAddr, String), Instant>,
}
impl Marks {
    fn note(&mut self, ip: IpAddr, wrong: u32, good: Option<String>, now: Instant) {
        let ip = network(ip);
        if wrong > 0 {
            self.wrong.retain(|_, (_, last)| now.duration_since(*last) < LAST);
            if self.wrong.len() >= KNOWN {
                let oldest = self.wrong.iter().min_by_key(|(_, (_, last))| *last).map(|(ip, _)| *ip);
                oldest.and_then(|ip| self.wrong.remove(&ip));
            }
            let known = self.wrong.entry(ip).or_insert((0, now));
            *known = (known.0.saturating_add(wrong), now);
        }
        let Some(name) = good else {
            return;
        };
        let pair = (ip, name);
        if !self.names.contains_key(&pair) {
            self.names.retain(|_, last| now.duration_since(*last) < MONTH);
            // Whoever has one login and many addresses does not push out everybody else.
            let own = self.names.keys().filter(|(_, name)| *name == pair.1).count() >= PLACES;
            if own || self.names.len() >= PAIRS {
                let these = self.names.iter().filter(|((_, name), _)| !own || *name == pair.1);
                let oldest = these.min_by_key(|(_, last)| **last).map(|(pair, _)| pair.clone());
                oldest.and_then(|pair| self.names.remove(&pair));
            }
        }
        self.names.insert(pair, now);
    }
    /// Whether an address has to wait before somebody new may try to log in there, and who does not.
    fn past(&self, ip: IpAddr, now: Instant) -> Past {
        let ip = network(ip);
        let wrong = self.wrong.get(&ip).copied();
        let held = wrong.is_some_and(|(count, last)| waits(count).is_some_and(|wait| now.duration_since(last) < wait));
        if !held {
            return Past::default();
        }
        let there = self.names.range((ip, String::new())..).take_while(|((other, _), _)| *other == ip);
        let names = there.filter(|(_, last)| now.duration_since(**last) < MONTH);
        Past { held, names: names.map(|((_, name), _)| name.clone()).collect() }
    }
}

/// Whoever has an address of IPv6 has all of its network.
fn network(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(six) => Ipv6Addr::from_bits(six.to_bits() >> 64 << 64).into(),
    }
}
fn waits(count: u32) -> Option<Duration> {
    let more = count.checked_sub(WRONG)?;
    Some(FIRST.saturating_mul(1 << more.min(10)).min(LAST))
}

/// Who hears the logins of a client, if there are any at this port. `past` says who has to wait for the
/// next one there, and the secret is that of the server.
fn guard(
    set: &Options,
    rules: &Rules,
    port: &Port,
    ip: IpAddr,
    (past, seed): (Past, Vec<u8>),
    end: &PipeWriter,
) -> io::Result<session::Door> {
    let mut door = session::Door {
        ways: rules.ways.clone(),
        closed: port.closed,
        guard: RefCell::new(None),
    };
    if !port.logins || rules.certificate.is_none() {
        door.ways.clear();
    }
    if door.ways.is_empty() {
        return Ok(door);
    }
    let from = literal(ip);
    match Logins::read(Settings::read(set.settings.as_deref())?.people.as_deref(), seed) {
        Ok(logins) => {
            door.ways.retain(|way| *way != Way::Scram || logins.has_locks());
            let tell = |text: &str| log(&set.tag, &format!("{text}, relay={from}"));
            door.guard = RefCell::new(Some(Guard::start((logins, past), ip, &tell, end.try_clone()?)?));
        }
        Err(why) => log(&set.tag, &format!("no logins: {why}")),
    }
    Ok(door)
}

/// Serve a client, in a process of its own. The files are read again, so that a change of them
/// counts for the next client.
fn guest(
    set: &Options,
    port: &Port,
    client: &TcpStream,
    ip: IpAddr,
    known: (Past, Vec<u8>),
    end: PipeWriter,
) -> io::Result<()> {
    let rules = rules(set)?;
    let own = identity(&rules)?;
    client.set_nonblocking(false)?;
    client.set_nodelay(true)?;
    client.set_write_timeout(Some(rules.command))?;
    let mut link = Link::new(Box::new(client.try_clone()?), Box::new(client.try_clone()?));
    // What needs root is done.
    let settings = Settings::read(set.settings.as_deref())?;
    let site = address::Site::read(set.aliases.as_deref(), &settings)?;
    let policy = Policy::read(&settings);
    let queue = queue(set);
    let door = guard(set, &rules, port, ip, known, &end)?;
    // Root can reach a filter whose socket is closed to others.
    let filters = rules.filters(port).map_err(|why| said(why, 78))?;
    let filters = Filters::open(&filters, &rules.macros);
    receiver(&queue)?;
    if port.tls {
        link.limit = rules.command;
        link.secure(own.clone().ok_or_else(|| io::Error::other("no certificate"))?)?;
    }
    let house = House {
        site: &site,
        rules: &rules,
        policy,
        queue: &queue,
        near: client.local_addr().ok().map(|near| near.ip().to_canonical()),
        ends: Ends {
            port: port.name.clone(),
            near: port.number,
            far: client.peer_addr().map_or(0, |far| far.port()),
        },
        door,
        filters: RefCell::new(filters),
        own: own.filter(|_| port.upgrade),
        tag: &set.tag,
        accepted: &|id| {
            if set.wait {
                return Ok(());
            }
            (&end).write_all(format!("{id}\n").as_bytes())
        },
    };
    session::serve(&house, named(ip), &mut link);
    // An end with unread bytes would take the last answer back from the client.
    if client.shutdown(std::net::Shutdown::Write).is_err() {
        // The client is gone already.
        return Ok(());
    }
    client.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut rest = [0; 4096];
    let mut most = 256;
    while most > 0 && matches!((&mut &*client).read(&mut rest), Ok(1..)) {
        most -= 1;
    }
    Ok(())
}

/// The name of a client, and whether it leads back to the client.
fn named(ip: IpAddr) -> Peer {
    let name = bu_dns::find_name(ip, Duration::from_secs(5)).ok().flatten();
    let name = name.filter(|name| exchange::is_domain(name));
    let sure = name.as_ref().is_some_and(|name| {
        let back = bu_inet::endpoints(name, 25).unwrap_or_default();
        back.iter().any(|one| one.ip().to_canonical() == ip)
    });
    Peer {
        ip: Some(ip),
        name,
        sure,
        user: None,
    }
}

/// -bs: serve the client at standard input and output. That is a program of this host, or a
/// connection that inetd(8) took.
pub fn stand(set: &Options) -> io::Result<u8> {
    let input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let client = TcpStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    if let Ok(from) = client.peer_addr() {
        // Each client has a server of its own here, so nobody would count the wrong logins.
        let port = Port {
            tls: false,
            upgrade: true,
            logins: false,
            ..rules(set)?.doors().swap_remove(0)
        };
        let ip = from.ip().to_canonical();
        let mut child = start(Some(ip), |end| {
            if let Err(e) = guest(set, &port, &client, ip, Default::default(), end) {
                log(&set.tag, &format!("no service: {}", bu_diag::file_error(&e)));
            }
        })?;
        let mut ids = Vec::new();
        while !child.over {
            child.read(&mut ids);
            deliver(set, &std::mem::take(&mut ids), false);
        }
        return Ok(0);
    }
    drop(client);
    let rules = rules(set)?;
    let filters = filter::chosen(&rules.filters, &rules.order).map_err(|why| said(why, 78))?;
    let filters = Filters::open(&filters, &rules.macros);
    let service = Service::new(set)?;
    let mut link = Link::new(Box::new(input), Box::new(output));
    let house = House {
        site: &service.site,
        rules: &rules,
        policy: Ok(Policy::default()),
        near: None,
        ends: Ends::default(),
        door: session::Door::default(),
        filters: RefCell::new(filters),
        queue: &service.queue,
        own: None,
        tag: &set.tag,
        accepted: &|id| {
            if !set.wait {
                service.one(id, false);
            }
            Ok(())
        },
    };
    let user = crate::caller().map(|(name, _)| name);
    let user = user.unwrap_or_else(|| bu_sys::user_ids().0.to_string().into_bytes());
    let peer = Peer {
        user: Some(user),
        ..Peer::default()
    };
    session::serve(&house, peer, &mut link);
    service.close();
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_logins_of_an_address() {
        assert_eq!([0, 9, 10, 11, 15, 16, u32::MAX].map(|n| waits(n).map(|wait| wait.as_secs())),
            [None, None, Some(60), Some(120), Some(1920), Some(3600), Some(3600)]);
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        let start = Instant::now();
        let mut marks = Marks::default();
        let (ann, bob) = (|| Some("ann".to_string()), || Some("bob".to_string()));
        let at = |after: u64| start + Duration::from_secs(after);
        let past = |held, names: &[&str]| Past { held, names: names.iter().map(|name| name.to_string()).collect() };
        // Ann logs in. Then somebody beside her tries passwords.
        let (hers, other, beside) = (ip("2001:db8:1:2:3::4"), ip("2001:db8:1:2::9"), ip("2001:db8:1:2::1"));
        marks.note(hers, 0, ann(), start);
        marks.note(other, 6, None, start);
        assert_eq!(marks.past(hers, start), past(false, &[]));
        marks.note(beside, 4, None, start);
        // The network has to wait, but for the name that has come in from there.
        for one in [hers, other, beside, ip("2001:db8:1:2:ff::")] {
            assert_eq!(marks.past(one, at(59)), past(true, &["ann"]));
            assert_eq!(marks.past(one, at(60)), past(false, &[]));
        }
        assert_eq!(marks.past(ip("2001:db8:1:3::9"), at(1)), past(false, &[]));
        // With IPv4 one address is all that somebody has. What others do there keeps nobody out who was in.
        let (one, two) = (ip("192.0.2.1"), ip("192.0.2.2"));
        marks.note(one, 0, ann(), start);
        marks.note(two, 0, bob(), start);
        marks.note(one, 100, None, start);
        assert_eq!(marks.past(one, at(3599)), past(true, &["ann"]));
        assert_eq!(marks.past(two, at(1)), past(false, &[]));
        // A login that works ends no wait of the others.
        marks.note(one, 0, bob(), at(1));
        assert_eq!(marks.past(one, at(2)), past(true, &["ann", "bob"]));
        // After 30 days a name is as new as any other.
        let month = MONTH.as_secs();
        marks.note(one, 100, None, at(month));
        assert_eq!(marks.past(one, at(month)), past(true, &["bob"]));
        // One name does not fill the list, and it keeps the last places.
        for i in 0..3 * PLACES as u64 {
            marks.note(ip(&format!("2001:db8:{i:x}::1")), 0, ann(), at(month + 1 + i));
        }
        assert_eq!(marks.names.len(), PLACES);
        marks.note(one, 0, bob(), at(month + 1000));
        assert_eq!(marks.names.len(), PLACES + 1);
        assert!(marks.names.contains_key(&(ip("2001:db8:12b::"), "ann".into())));
    }

    /// What a client's process tells the server.
    #[test]
    fn what_a_child_says() {
        let long = "n".repeat(logins::NAME);
        let mut ids = Vec::new();
        let (pipe, mut end) = io::pipe().unwrap();
        end.write_all(format!("A1\n!\n!\n+{long}\nB2\n").as_bytes()).unwrap();
        drop(end);
        let mut child = Child { pid: 0, pipe, ip: None, rest: Vec::new(), over: false, wrong: 0, good: None };
        while !child.over {
            child.read(&mut ids);
        }
        assert_eq!((ids, child.wrong, child.good), (vec!["A1".to_string(), "B2".into()], 2, Some(long)));
    }
}
