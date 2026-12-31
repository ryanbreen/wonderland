//! The answers to the challenges (RFC 8555 section 8). For http-01, files for a web server
//! that runs, or a server of our own while the authority asks. Records in the DNS, and what
//! the user does by hand, are in modules of their own.
use crate::{dns, manual, site, stop, talk::shown, talk::Talk, Failure, Run};
use bu_cipher::pem;
use bu_sys::socket::{self, Setting};
use bu_sys::Entry;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where the authority asks.
pub const PATH: &str = ".well-known/acme-challenge";

/// The answers of one order. They are gone once this is dropped.
#[derive(Default)]
pub struct Answers<'r> {
    made: Vec<Made>,
    server: Option<Server>,
    by_hand: Option<manual::Manual<'r>>,
    records: Option<dns::Records<'r>>,
    settings: Option<site::Held<'r>>,
}
/// A file or a folder that we made, by the open folder that it is in.
struct Made {
    place: Rc<File>,
    name: String,
    folder: bool,
}
impl Drop for Answers<'_> {
    fn drop(&mut self) {
        // What is inside of a folder came after it. A folder that somebody else has put
        // something into stays.
        for made in self.made.iter().rev() {
            let _ = entry(&made.place, &made.name).remove(made.folder);
        }
    }
}
fn entry<'a>(place: &'a File, name: &'a str) -> Entry<'a> {
    Entry {
        parent: Some(place),
        name: Path::new(name),
    }
}

/// How a name is proven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A file of the name's web server (section 8.3).
    Http,
    /// A TXT record below the name (section 8.4). Only this one proves names with `*`.
    Dns,
}
impl Kind {
    /// Its name in the protocol.
    pub fn name(self) -> &'static str {
        match self {
            Self::Http => "http-01",
            Self::Dns => "dns-01",
        }
    }
    fn of(text: &str) -> Option<Self> {
        match text {
            "http" | "http-01" => Some(Self::Http),
            "dns" | "dns-01" => Some(Self::Dns),
            _ => None,
        }
    }
}
/// The kinds of challenge that a plug-in can answer and that the user takes, the best first.
pub fn kinds(plugin: &str, wish: Option<&str>) -> Vec<Kind> {
    let able: &[Kind] = match plugin {
        "manual" => &[Kind::Http, Kind::Dns],
        name if name.starts_with("dns-") => &[Kind::Dns],
        _ => &[Kind::Http],
    };
    let Some(wish) = wish else {
        return able.to_vec();
    };
    let wish = wish.split(',').filter_map(|kind| Kind::of(kind.trim()));
    wish.filter(|kind| able.contains(kind)).collect()
}

/// A name, and what is to be there for it.
#[derive(Clone)]
pub struct Wanted {
    pub kind: Kind,
    /// Without the `*.` of a wildcard.
    pub name: String,
    pub token: String,
    pub text: String,
}
impl Wanted {
    pub fn new(kind: Kind, name: &str, token: &str, print: &str) -> Self {
        let whole = format!("{token}.{print}");
        Self {
            kind,
            name: name.strip_prefix("*.").unwrap_or(name).into(),
            token: token.into(),
            text: match kind {
                Kind::Http => whole,
                Kind::Dns => pem::encode_url(&bu_cipher::hash(256, whole.as_bytes())),
            },
        }
    }
    /// Where the authority looks for the text: an address, or a name of the DNS.
    pub fn place(&self) -> String {
        match self.kind {
            Kind::Http => format!("http://{}/{PATH}/{}", self.name, self.token),
            Kind::Dns => format!("_acme-challenge.{}", self.name),
        }
    }
}

/// Whether a token has only the characters that it can have, so that it is a file's name
/// and nothing else.
pub fn is_token(token: &str) -> bool {
    let digit = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (1..=200).contains(&token.len()) && token.chars().all(digit)
}

pub fn put<'r>(run: &'r Run<'r>, plugin: &str, wanted: &[Wanted]) -> Result<Answers<'r>, Failure> {
    let talk = run.talk;
    let mut answers = Answers::default();
    talk.info("Performing the following challenges:");
    for one in wanted {
        talk.info(&format!("{} challenge for {}", one.kind.name(), one.name));
    }
    if plugin == "manual" {
        answers.by_hand = Some(manual::put(run, wanted)?);
        return Ok(answers);
    }
    if let Some(kind) = site::Kind::named(plugin) {
        answers.settings = Some(site::put(run, kind, wanted)?);
        return Ok(answers);
    }
    if let Some(plugin) = dns::plugin(plugin) {
        answers.records = Some(dns::put(run, plugin, wanted)?);
        return Ok(answers);
    }
    if plugin == "standalone" {
        let texts = wanted
            .iter()
            .map(|own| (own.token.clone(), own.text.clone()));
        answers.server = Some(Server::start(run, texts.collect())?);
        return Ok(answers);
    }
    let mut folders = run.options.folders.clone();
    if let Some(last) = run.options.webroots.last() {
        let rest = wanted
            .iter()
            .any(|own| run.options.folder(&own.name).is_none());
        if rest {
            talk.info(&format!(
                "Using the webroot path {last} for all unmatched domains."
            ));
        }
    }
    for one in wanted {
        let known = folders
            .iter()
            .find(|(name, _)| *name == one.name)
            .map(|(_, own)| own.clone());
        let folder = match known.or_else(|| run.options.webroots.last().cloned()) {
            Some(folder) => folder,
            None => {
                let mut known: Vec<String> = folders.iter().map(|(_, own)| own.clone()).collect();
                known.dedup();
                ask(talk, &one.name, &known)?
            }
        };
        if !Path::new(&folder).is_dir() {
            return Err(Failure::Plain(format!(
                "{folder} does not exist or is not a directory"
            )));
        }
        folders.push((one.name.clone(), folder.clone()));
        answers
            .write(Path::new(&folder), one)
            .map_err(|error| Failure::io(&format!("{folder}/{PATH}"), &error))?;
    }
    run.asked.borrow_mut().clone_from(&folders);
    Ok(answers)
}
/// Ask for the folder of a name.
fn ask(talk: &Talk, name: &str, known: &[String]) -> Result<String, Failure> {
    let canceled = || {
        Failure::Plain(
            "Every requested domain must have a webroot when using the \
                                      webroot plugin."
                .into(),
        )
    };
    loop {
        if !known.is_empty() && talk.asks() {
            let mut choices = vec!["Enter a new webroot".to_string()];
            choices.extend_from_slice(known);
            let question = format!("Select the webroot for {name}:");
            match talk.menu(&question, &choices)?.ok_or_else(canceled)? {
                0 => {}
                other => return Ok(known[other - 1].clone()),
            }
        }
        loop {
            let Some(answer) = talk.input(&format!("Input the webroot for {name}:"), "")? else {
                if known.is_empty() {
                    return Err(canceled());
                }
                break;
            };
            if Path::new(&answer).is_dir() {
                let path = std::path::absolute(&answer);
                return Ok(path.map_or(answer, |path| shown(&path)));
            }
            talk.framed(&format!("{answer} does not exist or is not a directory"));
        }
    }
}
impl Answers<'_> {
    fn write(&mut self, root: &Path, one: &Wanted) -> io::Result<()> {
        // The web server has to be able to read all of it, whatever our umask.
        let mask = bu_sys::replace_umask(0o022);
        let written = self.place(root, one);
        bu_sys::replace_umask(mask);
        written
    }
    /// The webroot often belongs to another user, who can put links into it and change
    /// names while this runs. So each step goes from an open folder, and what is made stays
    /// ours: nothing that is there gets another owner or another mode.
    fn place(&mut self, root: &Path, one: &Wanted) -> io::Result<()> {
        let root = Entry {
            parent: None,
            name: root,
        };
        let mut place = Rc::new(root.open_read(true, true)?);
        for part in PATH.split('/') {
            let own = entry(&place, part);
            match own.create_directory(0o755) {
                Ok(()) => self.note(&place, part, true),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            let next = own.open_read(follows(&place, part)?, true)?;
            place = Rc::new(next);
        }
        let own = entry(&place, &one.token);
        let mut file = match own.create_new(0o644) {
            // A run that was cut off left it, and the authority still has the same token.
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    && own.status().is_ok_and(|status| status.is_file()) =>
            {
                own.remove(false)?;
                own.create_new(0o644)?
            }
            made => made?,
        };
        self.note(&place, &one.token, false);
        file.write_all(one.text.as_bytes())
    }
    fn note(&mut self, place: &Rc<File>, name: &str, folder: bool) {
        self.made.push(Made {
            place: place.clone(),
            name: name.into(),
            folder,
        });
    }
}
/// Whether a name is a link that can be followed. Only one that nobody can have made or
/// moved there but root and this user.
fn follows(place: &File, name: &str) -> io::Result<bool> {
    let link = entry(place, name).status()?;
    if !link.is_symlink() {
        return Ok(false);
    }
    let folder = place.metadata()?;
    let ours = |user: u32| user == 0 || user == bu_sys::user_ids().1;
    if ours(link.st_uid) && ours(folder.uid()) && folder.mode() & 0o022 == 0 {
        return Ok(true);
    }
    Err(io::Error::other(format!(
        "{name} is a link that another user can change, and waxseal does not follow it"
    )))
}

/// How long a client can take for a whole request.
const SLOW: Duration = Duration::from_secs(10);
/// Clients at a time. An authority asks from a few places.
const MOST: usize = 64;

/// A web server that knows nothing but the answers.
struct Server {
    ends: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}
impl Server {
    fn start(run: &Run, texts: BTreeMap<String, String>) -> Result<Self, Failure> {
        let port = run.options.number("http01_port").unwrap_or(80) as u16;
        let own = run
            .options
            .text("http01_address")
            .filter(|own| !own.is_empty());
        let addresses: Vec<SocketAddr> = match own {
            Some(name) => bu_inet::endpoints(name.as_bytes(), port).map_err(|error| {
                Failure::Plain(format!(
                    "--http-01-address {name}: {}",
                    bu_inet::lookup_reason(&error)
                ))
            })?,
            None => [IpAddr::from([0u16; 8]), IpAddr::from([0u8; 4])]
                .map(|address| SocketAddr::new(address, port))
                .into(),
        };
        let mut listeners = Vec::new();
        let mut trouble = None;
        for address in addresses {
            match listen(address) {
                Ok(listener) => listeners.push(listener),
                Err(error) => {
                    run.talk
                        .debug(&format!("{address}: {}", bu_sys::errno::reason(&error)));
                    // A port in use says more than an address that this machine lacks.
                    if trouble.is_none() || error.kind() == io::ErrorKind::AddrInUse {
                        trouble = Some(error);
                    }
                }
            }
        }
        let busy = |error: &io::Error| error.kind() == io::ErrorKind::AddrInUse;
        if let Some(error) = trouble.filter(|error| listeners.is_empty() || busy(error)) {
            return Err(Failure::Plain(match error.kind() {
                io::ErrorKind::AddrInUse => format!(
                    "Could not bind TCP port {port} because it is already in use by another \
                     process on this system (such as a web server). Please stop the program in \
                     question and then try again."
                ),
                io::ErrorKind::PermissionDenied => format!(
                    "Could not bind TCP port {port} because you don't have the appropriate \
                     permissions (for example, you aren't running this program as root)."
                ),
                _ => format!(
                    "Could not bind TCP port {port}: {}",
                    bu_sys::errno::reason(&error)
                ),
            }));
        }
        let ends = Arc::new(AtomicBool::new(false));
        let texts = Arc::new(texts);
        let count = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for listener in listeners {
            let (ends, texts, count) = (ends.clone(), texts.clone(), count.clone());
            let serve = move || accept(&listener, &ends, &texts, &count);
            let thread = std::thread::Builder::new().spawn(serve);
            threads.push(thread.map_err(|error| Failure::io("the web server", &error))?);
        }
        Ok(Self { ends, threads })
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.ends.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
fn listen(address: SocketAddr) -> io::Result<TcpListener> {
    let own = socket::create(address, socket::Kind::Stream)?;
    // Connections of an earlier run can still be ending.
    socket::set(own.as_fd(), Setting::ReuseAddress, 1)?;
    if address.is_ipv6() {
        socket::set(own.as_fd(), Setting::OnlySix, 1)?;
    }
    socket::set_local(own.as_fd(), address)?;
    socket::set_listening(own.as_fd(), 128)?;
    let own = TcpListener::from(own);
    own.set_nonblocking(true).map(|()| own)
}
fn accept(
    listener: &TcpListener,
    ends: &AtomicBool,
    texts: &Arc<BTreeMap<String, String>>,
    count: &Arc<AtomicUsize>,
) {
    while !ends.load(Ordering::Relaxed) && !stop::asked() {
        let wait = Some(Duration::from_millis(200));
        if !bu_inet::ready_either(listener, None, wait).is_ok_and(|(ready, _)| ready) {
            continue;
        }
        let Ok((stream, _)) = listener.accept() else {
            continue;
        };
        if count.fetch_add(1, Ordering::Relaxed) >= MOST {
            count.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let (texts, own) = (texts.clone(), count.clone());
        let serve = move || {
            let _ = serve(stream, &texts);
            own.fetch_sub(1, Ordering::Relaxed);
        };
        if std::thread::Builder::new().spawn(serve).is_err() {
            count.fetch_sub(1, Ordering::Relaxed);
        }
    }
}
/// What a client sends until its time is over.
struct Prompt<'a>(&'a TcpStream, Instant);
impl Read for Prompt<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let left = self.1.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(left))?;
        self.0.read(bytes)
    }
}
fn serve(stream: TcpStream, texts: &BTreeMap<String, String>) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(SLOW))?;
    let prompt = Prompt(&stream, Instant::now() + SLOW);
    let mut input = BufReader::new(prompt.take(1 << 16));
    let mut line = Vec::new();
    input.read_until(b'\n', &mut line)?;
    // The fields say nothing that matters here.
    let mut field = Vec::new();
    while input.read_until(b'\n', &mut field)? > 0 && !field.trim_ascii().is_empty() {
        field.clear();
    }
    let line = String::from_utf8_lossy(&line).into_owned();
    let mut words = line.split_ascii_whitespace();
    let (method, target) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    let token = target.strip_prefix(&format!("/{PATH}/"));
    let text = token.and_then(|token| texts.get(token));
    let (status, body) = match (method, text) {
        ("GET" | "HEAD", Some(text)) => ("200 OK", text.as_str()),
        ("GET" | "HEAD", None) => ("404 Not Found", "Not found\n"),
        _ => ("405 Method Not Allowed", "Only GET and HEAD\n"),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: \
         close\r\n\r\n",
        body.len()
    );
    let body = if method == "HEAD" { "" } else { body };
    let mut out = &stream;
    out.write_all([head.as_bytes(), body.as_bytes()].concat().as_slice())?;
    out.flush()
}

/// The user's order counts, and a plug-in takes only what it can do.
#[test]
fn kinds_of_challenge() {
    use Kind::*;
    for (plugin, wish, found) in [
        ("manual", None, &[Http, Dns][..]),
        ("manual", Some("dns, http-01"), &[Dns, Http]),
        ("manual", Some("tls-alpn-01,dns-01"), &[Dns]),
        ("webroot", Some("dns"), &[]),
        ("dns-rfc2136", Some("http,dns"), &[Dns]),
        ("dns-rfc2136", None, &[Dns]),
    ] {
        assert_eq!(kinds(plugin, wish), found, "{plugin} {wish:?}");
    }
}

/// The key authorization is that of RFC 8555 section 8.1.
#[test]
fn a_wildcard_is_proven_below_its_domain() {
    let own = Wanted::new(
        Kind::Dns,
        "*.example.org",
        "evaGxfADs6pSRb2LAv9IZf17Dt3juxGJ-PCt92wr-oA",
        "nP1qzpXGymHBrUEepNY9HCsQk7K8KhOypzEt62jcerQ",
    );
    assert_eq!(own.place(), "_acme-challenge.example.org");
    assert_eq!(own.text.len(), 43);
}

#[test]
fn tokens_are_names_of_files() {
    assert!(is_token("LoqXcYV8q5ONbJQxbmR7SCTNo3tiAXDfowyjxAjEuX0"));
    for bad in ["", "..", "a/b", "../../etc/passwd", "a b", "é"] {
        assert!(!is_token(bad), "{bad}");
    }
}
