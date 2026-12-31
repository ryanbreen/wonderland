//! gpg-agent(1): keeps the private keys of a user for gpg and ssh, remembers their passphrases for a
//! while, and has them asked for by pinentry. Programs never get a private key from it, but what one
//! signs and opens.
#![forbid(unsafe_code)]

mod ask;
mod cache;
mod card;
mod keys;
mod limits;
mod list;
mod options;
mod serve;
mod session;
mod ssh;
mod trust;

use ask::{Client, Front, Mode, Screen};
use bu_assuan::{
    fault::AGENT,
    place::{self, Home, Sockets},
    talk::Talk,
};
use bu_pgp::{
    say::{self, seconds, Console},
    store::{self, Store},
};
use bu_ssh::door::Door;
use bu_sys::shell::{self, Fork, Limit};
use cache::Cache;
use options::{Settings, Start};
use serve::{Bell, Kind};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fmt::Display,
    fs::{self, DirBuilder, File},
    io::{self, ErrorKind, Write},
    os::{
        fd::AsFd,
        unix::{fs::DirBuilderExt, fs::OpenOptionsExt, net::UnixStream, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
        Arc, Mutex, PoisonError, RwLock,
    },
    time::Duration,
};

type Result<T> = bu_assuan::Result<T>;

/// The version of GnuPG whose agent this one can stand in for, which programs ask for.
const LIKE: &str = "2.4.7";

/// The time since the machine started. It goes on while the machine sleeps, so that nothing is
/// remembered for longer than the user wants.
fn now() -> Duration {
    bu_sys::klog::boot_time().map_or(Duration::MAX, |now| {
        Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
    })
}

/// What all programs that talk to the agent share.
struct Agent {
    home: Home,
    sockets: Sockets,
    store: Store,
    start: Start,
    set: RwLock<Arc<Settings>>,
    cache: Mutex<Cache>,
    screen: Screen,
    cards: card::Cards,
    /// The terminal of whoever started the agent, or said that it is this one now.
    front: Mutex<Front>,
    /// Whoever has this changes a file with a list.
    lists: Mutex<()>,
    /// The salt and the digest of what ssh-add locked the keys with.
    lock: Mutex<Option<(Vec<u8>, Vec<u8>)>>,
    values: Mutex<BTreeMap<String, Vec<u8>>>,
    told_of_memory: AtomicBool,
    console: Mutex<Console>,
    bell: Mutex<Option<Bell>>,
    is_daemon: bool,
    /// How often something changed, how often a key did, and how often a card did.
    any: AtomicU32,
    key: AtomicU32,
    card: AtomicU32,
    clients: AtomicUsize,
    /// The commands in progress.
    works: AtomicUsize,
}
/// A command in progress.
struct Busy<'a>(&'a AtomicUsize);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
impl Agent {
    fn new(start: Start, set: Settings, sockets: Sockets, is_daemon: bool) -> Self {
        let own = Self {
            store: Store::new(&start.home.path),
            home: start.home.clone(),
            sockets,
            start,
            set: RwLock::default(),
            cache: Mutex::default(),
            screen: Screen::default(),
            cards: card::Cards::default(),
            front: Mutex::new(Front::here()),
            lists: Mutex::default(),
            lock: Mutex::default(),
            values: Mutex::default(),
            told_of_memory: AtomicBool::new(false),
            console: Mutex::new(Console::new("gpg-agent")),
            bell: Mutex::default(),
            is_daemon,
            any: AtomicU32::new(0),
            key: AtomicU32::new(0),
            card: AtomicU32::new(0),
            clients: AtomicUsize::new(0),
            works: AtomicUsize::new(0),
        };
        let mut front = own.front.lock().unwrap_or_else(PoisonError::into_inner);
        let told = |name: &str| set.text(name).map(|own| own.to_string_lossy().into_owned());
        for (name, variable) in [
            ("display", "DISPLAY"),
            ("ttyname", "GPG_TTY"),
            ("ttytype", "TERM"),
            ("xauthority", "XAUTHORITY"),
        ] {
            if let Some(value) = told(name) {
                front.set(variable, Some(value));
            }
        }
        if let Some(value) = told("lc-ctype") {
            front.ctype = value;
        }
        if let Some(value) = told("lc-messages") {
            front.messages = value;
        }
        drop(front);
        own.take(set);
        own
    }
    fn front(&self) -> Front {
        let own = self.front.lock().unwrap_or_else(PoisonError::into_inner);
        own.clone()
    }
    fn settings(&self) -> Arc<Settings> {
        Arc::clone(&self.set.read().unwrap_or_else(PoisonError::into_inner))
    }
    /// Go by these settings from now on.
    fn take(&self, set: Settings) {
        store::set_effort(
            set.number("s2k-count", 0) as usize,
            set.number("s2k-calibration", 0).min(60_000),
        );
        let console = self.console.lock().unwrap_or_else(PoisonError::into_inner);
        console.quiet.set(set.has("quiet"));
        console.verbose.set(set.count("verbose").min(255) as u8);
        if let Some(name) = set.text("log-file") {
            let mut how = File::options();
            // What programs ask for is nothing for others to read.
            let file = how.append(true).create(true).mode(0o600).open(name);
            match file {
                Ok(own) => console.set_log(own, true),
                Err(e) => console.log(format_args!(
                    "can't open '{}': {}",
                    name.display(),
                    bu_diag::file_error(&e)
                )),
            }
        }
        *self.set.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(set);
    }
    fn log(&self, text: impl Display) {
        let console = self.console.lock().unwrap_or_else(PoisonError::into_inner);
        console.info(text);
    }
    fn verbose(&self, text: impl Display) {
        let console = self.console.lock().unwrap_or_else(PoisonError::into_inner);
        console.verbose(text);
    }
    /// A time as the user's clock has it.
    fn time(&self) -> String {
        let console = self.console.lock().unwrap_or_else(PoisonError::into_inner);
        console.time(say::now(), "%Y-%m-%d %H:%M:%S")
    }
    fn busy(&self) -> Busy<'_> {
        self.works.fetch_add(1, Ordering::SeqCst);
        Busy(&self.works)
    }
    fn count_key(&self) {
        self.key.fetch_add(1, Ordering::Relaxed);
        self.any.fetch_add(1, Ordering::Relaxed);
    }
    fn ring(&self, number: u8) {
        let bell = self.bell.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(own) = &*bell {
            own.ring(number);
        }
    }
    /// The next secret whose time is over may be another one now.
    fn wake(&self) {
        self.ring(serve::WAKE);
    }
    fn end(&self) {
        self.ring(serve::END);
    }
    /// Read the settings again, and forget all passphrases.
    fn reload(&self) {
        self.log("SIGHUP received - re-reading configuration and flushing cache");
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.clear();
        drop(cache);
        self.cards.forget();
        self.cards.forgive_all();
        match self.start.settings() {
            Ok(set) => self.take(set),
            Err(why) => self.log(why),
        }
        self.wake();
    }
}

/// The end of the program with this status, after it said why.
struct Exit(u8);
type Done<T> = std::result::Result<T, Exit>;

fn say(text: impl Display) {
    bu_sys::eprintln!("gpg-agent: {text}");
}
fn failed(text: impl Display) -> Exit {
    say(text);
    Exit(2)
}
fn print(text: &str) -> Done<()> {
    let mut out = bu_sys::Stdout;
    let done = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    done.map_err(|e| failed(format_args!("standard output: {}", bu_diag::file_error(&e))))
}
/// A word for the shell that reads our lines.
fn quoted(path: &Path) -> String {
    let text = path.to_string_lossy();
    let plain = |c: char| c.is_alphanumeric() || "/._-+:@%,=".contains(c);
    match text.chars().all(plain) {
        true => text.into_owned(),
        // csh has a use for the ! even in quotes.
        false => format!("'{}'", text.replace('\'', "'\\''").replace('!', "'\\!'")),
    }
}

/// A socket for those who came by this way.
struct Way {
    door: Door,
    kind: Kind,
    path: PathBuf,
}
/// Listen at a path. None where another agent does that already.
fn listen(path: &Path, steals: bool) -> Done<Option<Door>> {
    let mut tries = 0;
    loop {
        if path.symlink_metadata().is_ok() {
            if !steals && place::connect(path).is_ok() {
                return Ok(None);
            }
            // Nobody listens there any more.
            if bu_ssh::door::number_of(path).is_some() {
                let _ = fs::remove_file(path);
            }
        }
        let e = match Door::listen(path) {
            Ok(own) => return Ok(Some(own)),
            Err(e) => e,
        };
        tries += 1;
        let name = path.display();
        return Err(failed(match e.kind() {
            // Another one was faster.
            ErrorKind::AlreadyExists if tries < 4 => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            ErrorKind::InvalidInput => format!("socket name '{name}' is too long"),
            _ => format!(
                "error binding socket to '{name}': {}",
                bu_diag::file_error(&e)
            ),
        }));
    }
}
/// Make a folder that is the user's alone, unless it is there.
fn folder(path: &Path) -> io::Result<bool> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}
/// All sockets of an agent.
fn ways(set: &Settings, sockets: &Sockets) -> Done<Vec<Way>> {
    let mut all = Vec::new();
    let usual = [
        (place::AGENT, "", Kind::Own),
        (place::EXTRA, "extra-socket", Kind::Far),
        (place::BROWSER, "browser-socket", Kind::Far),
        (place::SSH, "", Kind::Ssh),
    ];
    for (name, option, kind) in usual {
        let path = match set.text(option) {
            Some(own) if ["none", "/dev/null"].iter().any(|no| own == *no) => continue,
            Some(own) if own.as_encoded_bytes().contains(&b'/') => limits::system(own),
            Some(own) => sockets.folder.join(own),
            None => sockets.path(name),
        };
        let Some(door) = listen(&path, set.has("steal-socket"))? else {
            if kind == Kind::Own {
                return Err(failed(
                    "a gpg-agent is already running - not starting a new one",
                ));
            }
            say(format_args!(
                "another program listens at '{}'",
                path.display()
            ));
            continue;
        };
        all.push(Way { door, kind, path });
    }
    Ok(all)
}
/// The sockets that whoever started this made already.
fn given() -> Done<Vec<Way>> {
    let set = |name: &str| env::var(name).unwrap_or_default();
    let count = set("LISTEN_FDS").parse::<i32>().unwrap_or(0);
    if count < 1 || set("LISTEN_PID") != std::process::id().to_string() {
        return Err(failed("no sockets were given to this process"));
    }
    let names = set("LISTEN_FDNAMES");
    let mut names = names.split(':');
    let mut all = Vec::new();
    for number in 3..3 + count.min(16) {
        let kind = match names.next().unwrap_or_default() {
            "ssh" => Kind::Ssh,
            "extra" | "browser" => Kind::Far,
            "" | "std" => Kind::Own,
            other => return Err(failed(format_args!("no socket is called '{other}'"))),
        };
        let door = shell::duplicate_number(number).and_then(Door::given);
        let door = door.map_err(|e| failed(bu_diag::file_error(&e)))?;
        shell::close(number);
        let path = PathBuf::new();
        all.push(Way { door, kind, path });
    }
    Ok(all)
}
/// Leave the terminal, the files, and the folder of whoever started this.
fn leave() -> io::Result<()> {
    bu_sys::process::setsid()?;
    let null = File::options().read(true).write(true).open("/dev/null")?;
    for number in 0..3 {
        bu_sys::launch::redirect(&null.as_fd(), number)?;
    }
    env::set_current_dir("/")
}

/// Be the agent until something ends it.
fn agent(own: &Arc<Agent>, ways: Vec<Way>, parent: Option<u32>) -> Done<()> {
    own.log(format_args!(
        "{} started",
        bu_diag::version_line("gpg-agent", env!("CARGO_PKG_VERSION"))
    ));
    let done = serve::serve(own, ways, parent);
    let mut cache = own.cache.lock().unwrap_or_else(PoisonError::into_inner);
    cache.clear();
    drop(cache);
    own.log("stopped");
    done.map_err(|e| failed(bu_diag::file_error(&e)))
}
fn daemon(start: Start, set: Settings) -> Done<()> {
    let stays = set.has("no-detach") || start.command == Some("supervised");
    let command = start.operands.clone();
    if !stays && command.is_empty() {
        // What else whoever started this has open is nothing for a process that stays.
        let _ = bu_sys::accounts::session::close_from(3);
    }
    let home = &start.home;
    let mut made = Vec::new();
    if home.usual {
        made.push(home.path.clone());
    }
    made.push(home.path.join("private-keys-v1.d"));
    for path in made {
        if folder(&path).unwrap_or(false) && !set.has("quiet") {
            say(format_args!("directory '{}' created", path.display()));
        }
    }
    let sockets = Sockets::of(home, true);
    let mut ways = match start.command {
        Some("supervised") => given()?,
        _ => ways(&set, &sockets)?,
    };
    let for_ssh = set.has("enable-ssh-support");
    let ssh = ways.iter().find(|own| own.kind == Kind::Ssh);
    let ssh = ssh.map(|own| own.path.clone()).filter(|_| for_ssh);
    let shell = env::var_os("SHELL").unwrap_or_default();
    let csh = set.switch("csh", "sh", shell.as_encoded_bytes().ends_with(b"csh"));
    let line = ssh.as_ref().map(|own| match csh {
        true => format!("setenv SSH_AUTH_SOCK {};\n", quoted(own)),
        false => format!("SSH_AUTH_SOCK={}; export SSH_AUTH_SOCK;\n", quoted(own)),
    });
    let line = line.unwrap_or_default();
    let own = Agent::new(start, set, sockets, true);
    for way in ways.iter().filter(|own| !own.path.as_os_str().is_empty()) {
        own.verbose(format_args!("listening on socket '{}'", way.path.display()));
    }
    let own = Arc::new(own);
    if stays {
        print(&line)?;
        return agent(&own, ways, None);
    }
    let first = std::process::id();
    match shell::fork().map_err(|e| failed(format_args!("fork: {e}")))? {
        Fork::Child => {
            leave().map_err(|e| failed(bu_diag::file_error(&e)))?;
            return agent(&own, ways, (!command.is_empty()).then_some(first));
        }
        // The sockets are the other process's from here on.
        Fork::Parent(_) => ways.iter_mut().for_each(|own| own.door.forget()),
    }
    drop(ways);
    let Some((program, arguments)) = command.split_first() else {
        return print(&line);
    };
    let mut command = Command::new(program);
    command.args(arguments);
    if let Some(own) = ssh {
        command.env("SSH_AUTH_SOCK", own);
        command.env("gnupg_SSH_AUTH_SOCK_by", first.to_string());
    }
    let why = command.exec();
    say(format_args!(
        "failed to run the command: {}",
        bu_diag::file_error(&why)
    ));
    Err(Exit(1))
}
/// The socket that whoever started this left open, by its number. Debian's gpg-connect-agent names it
/// in this variable, and gives nothing on standard input.
fn left() -> Option<UnixStream> {
    let number = env::var("_assuan_connection_fd").ok()?;
    let number = number.parse().ok().filter(|own| *own > 2)?;
    let own = shell::duplicate_number(number).ok()?;
    shell::close(number);
    let own = UnixStream::from(own);
    own.local_addr().is_ok().then_some(own)
}
/// Answer whoever is at standard input, or at such a socket.
fn server(start: Start, set: Settings) -> Done<()> {
    let sockets = Sockets::of(&start.home, false);
    let own = Agent::new(start, set, sockets, false);
    let front = own.front();
    let lost = |e| failed(bu_diag::file_error(&e));
    let socket = left();
    let two = |own: &UnixStream| Ok((own.try_clone()?, own.try_clone()?));
    let (from, to): (Box<dyn io::Read + Send>, Box<dyn Write + Send>) =
        match socket.as_ref().map(two).transpose().map_err(lost)? {
            Some((from, to)) => (Box::new(from), Box::new(to)),
            None => (Box::new(io::stdin()), Box::new(bu_sys::Stdout)),
        };
    let mut client = Client {
        talk: Some(Talk::new(from, to, AGENT)),
        socket,
        front,
        mode: Mode::Ask,
        notify: false,
        far: false,
    };
    session::serve(&own, &mut client).map_err(lost)
}

fn run(args: impl Iterator<Item = OsString>) -> Done<()> {
    let start = Start::read(args).map_err(failed)?;
    let version = || {
        let line = bu_diag::version_line("gpg-agent", env!("CARGO_PKG_VERSION"));
        format!("{line}\n")
    };
    match start.command {
        Some("help") => return print(include_str!("help.txt")),
        Some("version") => return print(&version()),
        Some("warranty") => return print(bu_diag::LICENSE),
        Some("dump-options") => {
            let all = options::TABLE.iter().map(|own| format!("--{}\n", own.name));
            return print(&all.collect::<String>());
        }
        Some("use-standard-socket-p") => return Ok(()),
        _ => {}
    }
    // No copy of the memory gets into a file or to another process.
    let _ = shell::set_limit(Limit::Core, [Some(0); 2]);
    let _ = bu_sys::privilege::set_dumpable(false);
    let set = start.settings().map_err(failed)?;
    if let Some(own) = set.text("faked-system-time") {
        let own = own.to_string_lossy();
        let time = own.strip_suffix('!').unwrap_or(&own);
        let time = match time.split_once('T') {
            Some((day, clock)) => seconds(day, clock),
            None => time.parse().ok(),
        };
        say::set_now(time.unwrap_or(0), own.ends_with('!'));
    }
    match start.command {
        Some("gpgconf-test") => Ok(()),
        Some("gpgconf-list") => print(&options::listed()),
        Some("server") => server(start, set),
        Some("daemon" | "supervised") => daemon(start, set),
        _ => {
            let own = Sockets::of(&start.home, false).path(place::AGENT);
            match place::connect(&own) {
                Ok(_) => {
                    if !set.has("quiet") {
                        say("gpg-agent running and available");
                    }
                    Ok(())
                }
                Err(_) => Err(failed("no gpg-agent running in this session")),
            }
        }
    }
}
pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    match run(args.skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Exit(status)) => ExitCode::from(status),
    }
}
