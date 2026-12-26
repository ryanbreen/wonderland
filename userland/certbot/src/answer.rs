//! The answers to the http-01 challenges (RFC 8555 section 8.3): files for a web server
//! that runs, or a server of our own while the authority asks.
use crate::{stop, talk::shown, talk::Talk, Failure, Run};
use bu_sys::socket::{self, Kind, Setting};
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::fs::{fchown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Where the authority asks.
const PATH: &str = ".well-known/acme-challenge";

/// The answers of one order. They are gone once this is dropped.
#[derive(Default)]
pub struct Answers {
    files: Vec<PathBuf>,
    /// The folders that we made, the outer ones first.
    folders: Vec<PathBuf>,
    server: Option<Server>,
}
impl Drop for Answers {
    fn drop(&mut self) {
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
        // One that somebody else has put something into stays.
        for folder in self.folders.iter().rev() {
            let _ = std::fs::remove_dir(folder);
        }
    }
}

/// A name with the last part of the address, and what is to be there.
pub struct Wanted {
    pub name: String,
    pub token: String,
    pub text: String,
}

/// Whether a token has only the characters that it can have, so that it is a file's name
/// and nothing else.
pub fn is_token(token: &str) -> bool {
    let digit = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (1..=200).contains(&token.len()) && token.chars().all(digit)
}

pub fn put(run: &Run, plugin: &str, wanted: &[Wanted]) -> Result<Answers, Failure> {
    let talk = run.talk;
    let mut answers = Answers::default();
    talk.info("Performing the following challenges:");
    for one in wanted {
        talk.info(&format!("http-01 challenge for {}", one.name));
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
impl Answers {
    fn write(&mut self, root: &Path, one: &Wanted) -> io::Result<()> {
        // The web server has to be able to read all of it, whatever our umask, so the
        // owner is the one of the folder, and the modes are set.
        let owner = std::fs::metadata(root)?;
        let mut folder = root.to_path_buf();
        for part in PATH.split('/') {
            folder.push(part);
            match std::fs::DirBuilder::new().mode(0o755).create(&folder) {
                Ok(()) => {
                    self.folders.push(folder.clone());
                    let made = std::fs::File::open(&folder)?;
                    made.set_permissions(std::fs::Permissions::from_mode(0o755))?;
                    let _ = fchown(&made, Some(owner.uid()), Some(owner.gid()));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && folder.is_dir() => {}
                Err(error) => return Err(error),
            }
        }
        let path = folder.join(&one.token);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&path)?;
        self.files.push(path);
        file.write_all(one.text.as_bytes())?;
        file.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        let _ = fchown(&file, Some(owner.uid()), Some(owner.gid()));
        Ok(())
    }
}

/// How long a client can take for a request.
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
    let own = socket::create(address, Kind::Stream)?;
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
fn serve(stream: TcpStream, texts: &BTreeMap<String, String>) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(SLOW))?;
    stream.set_write_timeout(Some(SLOW))?;
    let mut input = BufReader::new(stream.try_clone()?.take(1 << 16));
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

#[test]
fn tokens_are_names_of_files() {
    assert!(is_token("LoqXcYV8q5ONbJQxbmR7SCTNo3tiAXDfowyjxAjEuX0"));
    for bad in ["", "..", "a/b", "../../etc/passwd", "a b", "é"] {
        assert!(!is_token(bad), "{bad}");
    }
}
