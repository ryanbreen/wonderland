//! ssh-keyscan(1): asks SSH servers for their host keys, many at once, and prints them for
//! known_hosts or for DNS.
#![forbid(unsafe_code)]

mod places;

use bu_inet::Family;
use bu_ssh::{
    certificate, config, key, known, letters,
    log::{self, Level},
    sshfp, Error, Greeted, Kind, Line, Offer,
};
use bu_sys::{
    shell::{self, Limit},
    socket,
};
use places::{Place, Places};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{self, Write},
    net::SocketAddr,
    os::{fd::AsFd, unix::ffi::OsStringExt},
    process::ExitCode,
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

/// The end of the program with this status, after it said why.
struct Exit(u8);
type Result<T> = std::result::Result<T, Exit>;

const USAGE: &str = "\
usage: ssh-keyscan [-46cDHqv] [-f file] [-O option] [-p port] [-T timeout]
                   [-t type] [host | addrlist namelist]
";
/// The most servers that are asked at the same time.
const MANY: u64 = 256;
/// How many times the patience of a wait a whole connection can take. A server has to answer three
/// times: with its name, with what it knows, and with its key.
const WAITS: u32 = 4;

fn usage() -> Exit {
    log::raw(USAGE.as_bytes());
    Exit(1)
}
fn fatal(text: &str) -> Exit {
    log::error(text);
    Exit(255)
}
fn why(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}
fn print(text: &[u8]) -> Result<()> {
    let mut out = io::stdout();
    let done = out.write_all(text).and_then(|()| out.flush());
    done.map_err(|error| fatal(&format!("standard output: {}", why(&error))))
}

/// The kinds of keys that one connection asks for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kinds {
    Rsa,
    Ecdsa,
    Ed25519,
}
impl Kinds {
    const ALL: [Self; 3] = [Self::Rsa, Self::Ecdsa, Self::Ed25519];
    fn kinds(self) -> &'static [Kind] {
        match self {
            Self::Rsa => &[Kind::Rsa],
            Self::Ecdsa => &[Kind::P256, Kind::P384, Kind::P521],
            Self::Ed25519 => &[Kind::Ed25519],
        }
    }
    fn named(name: &[u8]) -> Result<Self> {
        Ok(match &name.to_ascii_lowercase()[..] {
            b"rsa" | b"ssh-rsa" => Self::Rsa,
            b"ecdsa" | b"ecdsa-sha2-nistp256" | b"ecdsa-sha2-nistp384" | b"ecdsa-sha2-nistp521" => {
                Self::Ecdsa
            }
            b"ed25519" | b"ssh-ed25519" => Self::Ed25519,
            b"ecdsa-sk" | b"ed25519-sk" => {
                let name = config::shown(name);
                return Err(fatal(&format!(
                    "-t {name} is not supported: keys in hardware"
                )));
            }
            _ => {
                return Err(fatal(&format!(
                    "Unknown key type \"{}\"",
                    config::shown(name)
                )))
            }
        })
    }
}

struct Options {
    family: Family,
    kinds: Vec<Kinds>,
    certificates: bool,
    /// The hashes of records of DNS, when those are wanted.
    records: Option<Vec<u8>>,
    hidden: bool,
    quiet: bool,
    port: u16,
    patience: Duration,
    files: Vec<Vec<u8>>,
}
impl Options {
    fn read(words: &[Vec<u8>]) -> Result<(Self, usize)> {
        let (given, rest) = letters::read(words, b"46cDHqv", b"fOpTt").ok_or_else(usage)?;
        let mut options = Self {
            family: Family::Any,
            kinds: Kinds::ALL.to_vec(),
            certificates: false,
            records: None,
            hidden: false,
            quiet: false,
            port: 22,
            patience: Duration::from_secs(5),
            files: Vec::new(),
        };
        let mut hashes = sshfp::HASHES.to_vec();
        let mut records = false;
        let mut level = 0;
        for one in &given {
            let text = config::shown(one.value);
            match one.letter {
                b'4' => options.family = Family::V4,
                b'6' => options.family = Family::V6,
                b'c' => options.certificates = true,
                b'D' => records = true,
                b'H' => options.hidden = true,
                b'q' => options.quiet = true,
                b'v' => level += 1,
                b'f' => options.files.push(one.value.to_vec()),
                b'O' => {
                    let name = one.value.strip_prefix(b"hashalg=");
                    let name = name.ok_or_else(|| fatal("Unsupported -O option"))?;
                    let hash = sshfp::hash(name);
                    hashes = vec![hash.ok_or_else(|| fatal("Unsupported hash algorithm"))?];
                }
                b'p' => {
                    let port = config::port_number(one.value);
                    options.port = port.ok_or_else(|| {
                        log::plain(&format!("Bad port '{text}'"));
                        Exit(1)
                    })?;
                }
                b'T' => {
                    let time = config::seconds(one.value).filter(|time| *time > 0);
                    let time = time.ok_or_else(|| {
                        log::plain(&format!("Bad timeout '{text}'"));
                        usage()
                    })?;
                    options.patience = Duration::from_secs(time.into());
                }
                _ => {
                    let names = one.value.split(|byte| *byte == b',');
                    let names = names.filter(|name| !name.is_empty());
                    options.kinds = names.map(Kinds::named).collect::<Result<_>>()?;
                    options.kinds.sort_unstable();
                    options.kinds.dedup();
                }
            }
        }
        log::set(match level {
            0 => Level::Info,
            1 => Level::Debug,
            2 => Level::Debug2,
            _ => Level::Debug3,
        });
        options.records = records.then_some(hashes);
        Ok((options, rest))
    }
}

/// What came of one server.
#[derive(Default)]
struct Told {
    out: String,
    errors: Vec<String>,
    found: bool,
}
/// The first of the addresses that takes a connection.
fn connect(addresses: &[SocketAddr], options: &Options) -> Option<(Line, SocketAddr)> {
    addresses.iter().find_map(|address| {
        let done = || -> io::Result<Line> {
            let socket = socket::create(*address, socket::Kind::Stream)?;
            socket::set_remote(socket.as_fd(), *address, Some(options.patience))?;
            let line = Line::new(socket, None)?;
            line.be_patient(Some(options.patience));
            let most = options.patience.saturating_mul(WAITS);
            if let Some(end) = Instant::now().checked_add(most) {
                line.end_at(end);
            }
            Ok(line)
        };
        match done() {
            Ok(line) => Some((line, *address)),
            Err(error) => {
                log::debug(&format!("connect to {address}: {}", why(&error)));
                None
            }
        }
    })
}
/// What a server says, by the name that it was reached by, over a connection that asks for keys of these kinds.
fn ask(line: Line, host: &str, place: &Place, kinds: Kinds, options: &Options) -> Told {
    let mut told = Told::default();
    let mut offer = Offer::default();
    offer.hosts = kinds.kinds().to_vec();
    if options.certificates {
        let names = kinds
            .kinds()
            .iter()
            .flat_map(|kind| certificate::algorithms(*kind));
        offer.signatures = names.copied().collect();
    }
    let run = || -> std::result::Result<Vec<u8>, Error> {
        let greeted = Greeted::open(line, offer)?;
        if !options.quiet {
            let mark = if options.records.is_some() { ';' } else { '#' };
            let name = log::shown(&String::from_utf8_lossy(greeted.server()));
            // Not the name that is to be hidden. The names of records of DNS are in the open.
            told.out += &match options.hidden && options.records.is_none() {
                true => format!("{mark} {name}\n"),
                false => format!("{mark} {host}:{} {name}\n", options.port),
            };
        }
        Ok(greeted.agree()?.key().to_vec())
    };
    match run() {
        Ok(key) => {
            told.found = true;
            told.out += &lines(&key, place, options);
        }
        Err(Error::Cut) => {
            let text = format!("{host}: Connection closed by remote host");
            told.errors.push(text);
        }
        // A server that has no key of a kind is no failure, and one that is not there is common in
        // a network.
        Err(error) => log::debug(&format!("{host}: {error}")),
    }
    told
}
/// The lines for a key.
fn lines(public: &[u8], place: &Place, options: &Options) -> String {
    let name = |name: &String| match options.port {
        22 => name.clone(),
        port => format!("[{name}]:{port}"),
    };
    if let Some(hashes) = &options.records {
        let names = place.names.iter();
        let lines = names.flat_map(|name| {
            hashes
                .iter()
                .filter_map(|hash| sshfp::line(name, public, *hash))
        });
        return lines.collect();
    }
    let kind = bu_ssh::wire::Fields(public).string().unwrap_or_default();
    let kind = String::from_utf8_lossy(kind);
    let digits = key::encode(public);
    let digits = String::from_utf8_lossy(&digits);
    // A certificate is no line of known_hosts: that has the key of its authority.
    if options.certificates {
        return format!("{kind} {digits}\n");
    }
    let lines = place.names.iter().map(name).map(|name| {
        let name = match options.hidden {
            true => bu_cipher::random().map(|salt| known::hashed(&name, &salt)),
            false => Ok(name),
        };
        match name {
            Ok(name) => format!("{name} {kind} {digits}\n"),
            // Never the name that was to be hidden.
            Err(error) => {
                log::error(&format!("random numbers: {}", why(&error)));
                String::new()
            }
        }
    });
    lines.collect()
}
/// Ask one server for all kinds of keys.
fn scan(place: &Place, options: &Options) -> Told {
    let mut told = Told::default();
    // A name is looked up only when nothing before it took a connection.
    let reached = place.addresses.iter().find_map(|host| {
        match bu_inet::endpoints_of(host.as_bytes(), options.port, options.family) {
            Ok(found) => connect(&found, options).map(|found| (host, found)),
            Err(error) => {
                let why = bu_inet::lookup_reason(&error);
                let text = format!("getaddrinfo {}: {why}", log::shown(host));
                told.errors.push(text);
                None
            }
        }
    });
    let (Some((host, (line, address))), Some((first, others))) =
        (reached, options.kinds.split_first())
    else {
        return told;
    };
    // The others go to the same address, which is there.
    let all = thread::scope(|scope| {
        let others: Vec<_> = others
            .iter()
            .map(|kinds| {
                let run = || {
                    let line = connect(&[address], options).map(|(line, _)| line);
                    line.map(|line| ask(line, host, place, *kinds, options))
                };
                (run, thread::Builder::new().spawn_scoped(scope, run))
            })
            .collect();
        let mut all = vec![ask(line, host, place, *first, options)];
        // When the system gives no more threads, this one asks for the others in turn.
        let others = others.into_iter().map(|(run, other)| match other {
            Ok(other) => other.join().ok().flatten(),
            Err(_) => run(),
        });
        all.extend(others.map(Option::unwrap_or_default));
        all
    });
    for one in all {
        told.out += &one.out;
        told.found |= one.found;
        for error in one.errors {
            // The same for each kind is told once.
            if !told.errors.contains(&error) {
                told.errors.push(error);
            }
        }
    }
    told
}

fn run(words: &[Vec<u8>]) -> Result<()> {
    match words.first().map(|word| &word[..]) {
        Some(b"--help") => return print(include_str!("help.txt").as_bytes()),
        Some(b"--version") => {
            let version = env!("CARGO_PKG_VERSION");
            return print(format!("ssh-keyscan (Wonderland) {version}\n").as_bytes());
        }
        _ => {}
    }
    let (options, rest) = Options::read(words)?;
    let operands = &words[rest..];
    if operands.is_empty() && options.files.is_empty() {
        return Err(usage());
    }
    let places = Places::new(operands, &options.files, options.family)?;
    // Each server takes three connections, and a lookup has files of its own.
    let room = shell::limit(Limit::Files).map_or(MANY, |[now, _]| now.unwrap_or(u64::MAX) / 6);
    let workers = room.clamp(1, MANY);
    let places = Mutex::new(places.enumerate());
    let (send, receive) = mpsc::channel();
    let mut found = false;
    thread::scope(|scope| {
        let mut started = 0;
        for _ in 0..workers {
            let (send, places, options) = (send.clone(), &places, &options);
            let work = move || loop {
                let next = places.lock().ok().and_then(|mut places| places.next());
                let Some((at, place)) = next else {
                    break;
                };
                if send.send((at, scan(&place, options))).is_err() {
                    break;
                }
            };
            // As many as the system gives.
            match thread::Builder::new().spawn_scoped(scope, work) {
                Ok(_) => started += 1,
                Err(_) if started > 0 => break,
                Err(error) => return Err(fatal(&format!("threads: {}", why(&error)))),
            }
            // A single server needs no crowd.
            if places
                .lock()
                .is_ok_and(|places| places.size_hint().1 == Some(0))
            {
                break;
            }
        }
        drop(send);
        // In the order of the user, whichever server is the first to answer.
        let mut waiting = BTreeMap::new();
        let mut next = 0;
        for (at, told) in &receive {
            waiting.insert(at, told);
            while let Some(told) = waiting.remove(&next) {
                next += 1;
                found |= told.found;
                for error in &told.errors {
                    log::error(error);
                }
                print(told.out.as_bytes())?;
            }
        }
        Ok(())
    })?;
    if found {
        Ok(())
    } else {
        Err(Exit(1))
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<Vec<u8>> = argv.skip(1).map(OsStringExt::into_vec).collect();
    match run(&words) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Exit(status)) => ExitCode::from(status),
    }
}
