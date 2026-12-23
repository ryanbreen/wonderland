//! httpd: a small web server for files, CGI programs, and other servers. The
//! protocol follows RFC 9110, RFC 9112, and RFC 3875, and the options, the
//! configuration, and the texts follow the help and the output of the capture
//! image's BusyBox, run as a black box.
#![forbid(unsafe_code)]
mod config;
mod program;
mod reply;
mod request;

use bu_diag::{file_error, Diagnostics};
use bu_opt::{Arg, Parsed, Spec};
use bu_service::server;
use config::{say, Config};
use program::Program;
use request::Request;
use std::{
    ffi::{OsStr, OsString},
    fmt::Display,
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{mpsc, Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

const HELP: &str = "Usage: httpd [OPTION]...
  or:  httpd -d STRING | -e STRING | -m STRING
Serve the files below a directory, and its cgi-bin programs, over HTTP.
  -c FILE         read this configuration (HOME/httpd.conf, or /etc/httpd.conf)
  -f              stay in the foreground, and say on standard error where it
                  listens
  -h HOME         serve this directory (.)
  -i              answer one request on standard input and output, for inetd
  -p [IP:]PORT    listen here (80 on every address)
  -r REALM        what a browser shows when it asks for a password
  -u USER[:GRP]   change to this user and group after the port is bound
  -v              log each response to standard error; -vv logs each URL too
  -d STRING       decode the %XX codes and the plus signs of STRING
  -e STRING       encode STRING for HTML
  -m STRING       hash the password STRING for the configuration
";
const TABLE: &[Spec] = &[
    Spec::short_value("config", 'c'),
    Spec::short_only("foreground", 'f'),
    Spec::short_value("home", 'h'),
    Spec::short_only("inetd", 'i'),
    Spec::short_value("port", 'p'),
    Spec::short_value("realm", 'r'),
    Spec::short_value("user", 'u'),
    Spec::short_only("verbose", 'v'),
    Spec::short_value("decode", 'd'),
    Spec::short_value("encode", 'e'),
    Spec::short_value("hash", 'm'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
/// A client has this long to send its request, and for each later step.
const PATIENCE: Duration = Duration::from_secs(60);
/// How many clients it serves at once. More wait.
const CLIENTS: usize = 128;

pub struct Server {
    config: Config,
    /// The pages of the configuration's `E` lines.
    pages: Vec<(u16, Vec<u8>)>,
    realm: String,
    verbose: usize,
}

enum Input {
    /// A connection, and when its request must be there.
    Socket(TcpStream, Option<Instant>),
    Other(Box<dyn Read + Send>),
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Other(input) => input.read(buf),
            Self::Socket(stream, until) => {
                let left =
                    until.map_or(PATIENCE, |at| at.saturating_duration_since(Instant::now()));
                if left.is_zero() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                stream.set_read_timeout(Some(left))?;
                stream.read(buf)
            }
        }
    }
}

pub struct Client {
    input: BufReader<Input>,
    output: Box<dyn Write + Send>,
    peer: Option<SocketAddr>,
}

impl Client {
    fn connection(stream: &TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let until = Instant::now() + PATIENCE;
        Ok(Self {
            input: BufReader::new(Input::Socket(stream.try_clone()?, Some(until))),
            output: Box::new(stream.try_clone()?),
            peer: Some(stream.peer_addr()?),
        })
    }

    /// The rest of the input, for whoever reads the body.
    fn take_input(&mut self) -> BufReader<Input> {
        let none = Input::Other(Box::new(io::empty()));
        std::mem::replace(&mut self.input, BufReader::new(none))
    }
}

pub enum Failure {
    /// Nothing was sent yet. Send this status with this explanation.
    Refused(u16, &'static str),
    Io(io::Error),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn refused<T>(status: u16) -> Result<T, Failure> {
    Err(Failure::Refused(status, ""))
}

fn not_found() -> Failure {
    Failure::Refused(404, reply::NOT_FOUND)
}

/// Compare without telling by the time it takes how much was right.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

/// Whether this is the password that the configuration has as it is, or as
/// its hash. `*` is no password at all.
fn matches(password: &[u8], kept: &[u8]) -> bool {
    if kept == b"*" {
        return false;
    }
    let Some(text) = std::str::from_utf8(kept)
        .ok()
        .filter(|text| text.starts_with('$'))
    else {
        return same(password, kept);
    };
    let hash = match text
        .strip_prefix("$1$")
        .and_then(|rest| rest.split_once('$'))
    {
        Some((salt, _)) => bu_crypt::md5::crypt(password, salt),
        None => match text.rsplit_once('$') {
            Some((setting, _)) => bu_crypt::crypt(password, setting),
            None => return same(password, kept),
        },
    };
    hash.is_ok_and(|hash| same(hash.as_bytes(), kept))
}

fn runs(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

impl Server {
    fn log(&self, client: &Client, level: usize, text: impl Display) {
        if self.verbose >= level {
            let from = client.peer.map_or("httpd".into(), |peer| peer.to_string());
            let _ = io::stderr().write_all(format!("{from}: {text}\n").as_bytes());
        }
    }

    /// The user whose name and password the request has, if the path needs
    /// one. The lines for the longest path that leads there decide.
    fn authorize(&self, request: &Request, more: &[Config]) -> Result<Option<Vec<u8>>, Failure> {
        let leads = |path: &[Vec<u8>]| {
            // A file system may take another case for the same name.
            let parts = &request.path.parts;
            path.len() <= parts.len()
                && path
                    .iter()
                    .zip(parts)
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
        };
        let logins = || {
            let all = std::iter::once(&self.config).chain(more);
            all.flat_map(|config| &config.logins)
                .filter(|login| leads(&login.path))
        };
        let Some(longest) = logins().map(|login| login.path.len()).max() else {
            return Ok(None);
        };
        let given = request.field("authorization").and_then(|value| {
            let (scheme, code) = value.split_at_checked(6)?;
            let basic = scheme.eq_ignore_ascii_case(b"basic ");
            let text = basenc::decode_base64(code.trim_ascii()).filter(|_| basic)?;
            let colon = text.iter().position(|&b| b == b':')?;
            Some((text[..colon].to_vec(), text[colon + 1..].to_vec()))
        });
        let Some((user, password)) = given else {
            return refused(401);
        };
        let known = logins().any(|login| {
            login.path.len() == longest && login.user == user && matches(&password, &login.password)
        });
        if known {
            Ok(Some(user))
        } else {
            refused(401)
        }
    }

    fn answer(&self, client: &mut Client, request: &Request) -> Result<(), Failure> {
        let parts = &request.path.parts;
        // Each directory on the way may have rules of its own.
        let (mut place, mut more) = (PathBuf::from("."), Vec::new());
        for (n, part) in parts.iter().enumerate() {
            place.push(OsStr::from_bytes(part));
            match Config::directory(&place.join("httpd.conf"), &parts[..=n]) {
                Ok(found) => more.extend(found),
                // Rules that can't be read may well be against this client.
                Err(_) => return refused(403),
            }
        }
        let peer = client.peer.map(|peer| peer.ip());
        let mut rules = std::iter::once(&self.config).chain(&more);
        if !rules.all(|config| config.allows(peer)) {
            return refused(403);
        }
        let user = self.authorize(request, &more)?;
        let user = user.as_deref();
        let is = |part: Option<&Vec<u8>>, name: &str| {
            part.is_some_and(|part| part.eq_ignore_ascii_case(name.as_bytes()))
        };
        if is(parts.last(), "httpd.conf") {
            return refused(403);
        }
        let mut proxies = self.config.proxies.iter();
        if let Some(proxy) = proxies.find(|proxy| request.path.under(&proxy.path)) {
            return self.pass_on(client, request, proxy);
        }
        if is(parts.first(), "cgi-bin") && (parts.len() > 1 || request.path.directory) {
            return self.script(client, request, user);
        }

        let mut found = fs::metadata(&place).map_err(|_| not_found())?;
        if found.is_dir() {
            if !request.path.directory {
                return Ok(self.redirect(client, request)?);
            }
            place.push(OsStr::from_bytes(
                self.config.index.as_deref().unwrap_or(b"index.html"),
            ));
            match fs::metadata(&place) {
                Ok(index) if index.is_file() => found = index,
                _ if runs(Path::new("cgi-bin/index.cgi")) => {
                    let mut index = Program::new("cgi-bin".into(), b"index.cgi");
                    index.name = b"/cgi-bin/index.cgi".to_vec();
                    return self.run(client, request, &index, user);
                }
                _ => return Err(not_found()),
            }
        } else if request.path.directory {
            return Err(not_found());
        }
        let extension = place.extension().unwrap_or_default().as_bytes();
        let mut programs = self.config.programs.iter();
        if let Some((_, interpreter)) =
            programs.find(|(name, _)| name.eq_ignore_ascii_case(extension))
        {
            let (Some(directory), Some(file)) = (place.parent(), place.file_name()) else {
                return Err(not_found());
            };
            if !found.is_file() {
                return Err(not_found());
            }
            let mut program = Program::new(directory.into(), file.as_bytes());
            program.interpreter = Some(OsStr::from_bytes(interpreter).to_owned());
            program.name = [&b"/"[..], &parts.join(&b'/')].concat();
            return self.run(client, request, &program, user);
        }
        if !matches!(&request.method[..], b"GET" | b"HEAD") {
            return Err(Failure::Refused(
                501,
                "The requested method is not recognized",
            ));
        }
        let deepest = more.iter().rev().chain([&self.config]);
        let types: Vec<_> = deepest.flat_map(|config| config.types.clone()).collect();
        self.file(client, request, &place, &types)
    }

    /// Run the first file on a path below cgi-bin. The rest is for it.
    fn script(
        &self,
        client: &mut Client,
        request: &Request,
        user: Option<&[u8]>,
    ) -> Result<(), Failure> {
        let parts = &request.path.parts;
        let mut directory = PathBuf::from(OsStr::from_bytes(&parts[0]));
        for (n, part) in parts.iter().enumerate().skip(1) {
            let path = directory.join(OsStr::from_bytes(part));
            let found = fs::metadata(&path).map_err(|_| not_found())?;
            if found.is_dir() {
                directory = path;
                continue;
            }
            if !runs(&path) {
                break;
            }
            let mut program = Program::new(directory, part);
            program.name = [&b"/"[..], &parts[..=n].join(&b'/')].concat();
            for part in &parts[n + 1..] {
                program.info.extend([b"/", &part[..]].concat());
            }
            if request.path.directory {
                program.info.push(b'/');
            }
            return self.run(client, request, &program, user);
        }
        match parts.len() {
            1 => refused(403),
            _ => Err(not_found()),
        }
    }

    /// Answer the one request of a connection.
    fn serve(&self, client: &mut Client) -> io::Result<()> {
        let request = match Request::read(&mut client.input)? {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err((status, text)) => return self.refuse(client, status, text, false),
        };
        if let Input::Socket(_, until) = client.input.get_mut() {
            *until = None;
        }
        let shown: String = request.target.escape_ascii().to_string();
        self.log(client, 2, format_args!("url:{shown}"));
        match self.answer(client, &request) {
            Err(Failure::Refused(status, text)) => {
                self.refuse(client, status, text, request.method == b"HEAD")
            }
            Err(Failure::Io(e)) => Err(e),
            Ok(()) => Ok(()),
        }
    }

    fn connection(&self, stream: &TcpStream) -> io::Result<()> {
        let mut client = Client::connection(stream)?;
        let served = self.serve(&mut client);
        let _ = client.output.flush();
        server::close(stream);
        served
    }

    fn listen(self: Arc<Self>, listener: &TcpListener) -> ! {
        // A place in this queue is a place at the server.
        let (enter, leave) = mpsc::sync_channel::<()>(CLIENTS);
        let leave = Arc::new(Mutex::new(leave));
        loop {
            let _ = enter.send(());
            let started = listener.accept().and_then(|(stream, _)| {
                let (server, leave) = (Arc::clone(&self), Arc::clone(&leave));
                std::thread::Builder::new().spawn(move || {
                    // A client that has gone is no news.
                    let _ = server.connection(&stream);
                    let _ = leave.lock().unwrap_or_else(PoisonError::into_inner).recv();
                })
            });
            if started.is_err() {
                let _ = leave.lock().unwrap_or_else(PoisonError::into_inner).recv();
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Answer the request on standard input, as inetd starts it.
    fn inetd(&self) -> io::Result<()> {
        let input: OwnedFd = io::stdin().as_fd().try_clone_to_owned()?;
        let stream = TcpStream::from(input.try_clone()?);
        if stream.peer_addr().is_ok() {
            return self.connection(&stream);
        }
        let output = io::stdout().as_fd().try_clone_to_owned()?;
        self.serve(&mut Client {
            input: BufReader::new(Input::Other(Box::new(File::from(input)))),
            output: Box::new(File::from(output)),
            peer: None,
        })
    }
}

/// Go to the directory to serve, and read what to do there.
fn prepare(home: &OsStr, file: Option<&OsStr>) -> Result<Server, String> {
    let enter = |home: &OsStr| {
        let entered = std::env::set_current_dir(home);
        entered.map_err(|e| {
            format!(
                "can't change directory to '{}': {}",
                home.display(),
                file_error(&e)
            )
        })
    };
    enter(home)?;
    let failed = |path: &Path, e: &io::Error| format!("{}: {}", path.display(), file_error(e));
    let mut config = Config::default();
    let usual = ["httpd.conf", "/etc/httpd.conf"].map(Path::new);
    let files = file.map_or(usual.to_vec(), |file| vec![Path::new(file)]);
    for path in files {
        match Config::main(path) {
            Ok(found) => {
                config = found;
                break;
            }
            Err(e) if file.is_none() && e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(failed(path, &e)),
        }
    }
    if let Some(home) = &config.home {
        enter(OsStr::from_bytes(home))?;
    }
    let mut pages = Vec::new();
    for (code, path) in &config.pages {
        let path = Path::new(OsStr::from_bytes(path));
        match fs::read(path) {
            Ok(page) => pages.push((*code, page)),
            Err(e) => say(&failed(path, &e)),
        }
    }
    Ok(Server {
        config,
        pages,
        realm: "Web Server Authentication".into(),
        verbose: 0,
    })
}

fn encode(text: &[u8]) -> String {
    let encode = |&b: &u8| match b.is_ascii_alphanumeric() {
        true => char::from(b).to_string(),
        false => format!("&#{b};"),
    };
    text.iter().map(encode).collect()
}

fn decode(text: &[u8]) -> Vec<u8> {
    let spaced: Vec<u8> = text
        .iter()
        .map(|&b| if b == b'+' { b' ' } else { b })
        .collect();
    bu_http::url::decode(&spaced)
}

fn hash(password: &[u8]) -> Result<Vec<u8>, String> {
    let salt = bu_crypt::salt()?;
    let hash = bu_crypt::md5::crypt(password, &salt[..8])?;
    Ok(format!("{hash}\n").into_bytes())
}

fn run(parsed: &Parsed, args: &[OsString], detached: bool) -> Result<ExitCode, String> {
    let has = |key| parsed.options.iter().any(|o| o.name == key);
    let value = |key| {
        let last = parsed.options.iter().rev().find(|o| o.name == key);
        last.and_then(|o| o.value)
    };
    let port = value("port").unwrap_or(OsStr::new("80"));
    let address = server::address_and_port(port, b"tcp")
        .map_err(|_| format!("bad address '{}'", port.display()))?;
    let user = value("user");
    let identity = user.map(server::identity).transpose()?;
    if !has("foreground") && !has("inetd") && !detached {
        return server::detach("httpd", args).map_err(|e| file_error(&e));
    }
    let mut server = prepare(value("home").unwrap_or(OsStr::new(".")), value("config"))?;
    if let Some(realm) = value("realm") {
        let realm = realm.to_string_lossy();
        let shown = realm.chars().filter(|c| !c.is_control());
        let escaped = shown.flat_map(|c| {
            matches!(c, '"' | '\\')
                .then_some('\\')
                .into_iter()
                .chain([c])
        });
        server.realm = escaped.collect();
    }
    server.verbose = parsed
        .options
        .iter()
        .filter(|o| o.name == "verbose")
        .count();
    // Nothing is served before this, or when it fails.
    let become_user = || match (&identity, user) {
        (Some(identity), Some(user)) => identity.assume().map_err(|e| {
            format!(
                "can't change to user {}: {}",
                user.display(),
                file_error(&e)
            )
        }),
        _ => Ok(()),
    };
    if has("inetd") {
        become_user()?;
        // A client that has gone is no news here either.
        let _ = server.inetd();
        return Ok(ExitCode::SUCCESS);
    }
    let listener = TcpListener::bind(address).map_err(server::bound)?;
    become_user()?;
    if detached {
        server::ready().map_err(|e| file_error(&e))?;
    } else {
        say(&format!(
            "listening on {}",
            listener.local_addr().map_err(server::bound)?
        ));
    }
    Arc::new(server).listen(&listener)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("httpd");
    let args: Vec<_> = argv.skip(1).collect();
    let (detached, args) = server::arguments(&args);
    let parsed = match bu_opt::getopt_native(TABLE, args) {
        Ok(parsed) => parsed,
        Err(e) => return diag.usage_os(&e, 1),
    };
    let mut text = None;
    for option in &parsed.options {
        let value = option.value.unwrap_or_default().as_bytes();
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "decode" => text = Some(Ok(decode(value))),
            "encode" => text = Some(Ok(encode(value).into_bytes())),
            "hash" => text = Some(hash(value)),
            _ => (),
        }
    }
    if let Some(extra) = parsed.operands.first() {
        return diag.usage(format_args!("extra operand '{}'", extra.display()), 1);
    }
    match text {
        Some(Ok(text)) => {
            let mut out = io::stdout();
            let written = out.write_all(&text).and_then(|()| out.flush());
            return bu_sys::finish("httpd", written);
        }
        Some(Err(message)) => return diag.error(message, 1),
        None => (),
    }
    match run(&parsed, args, detached) {
        Ok(status) => status,
        Err(message) => diag.error(message, 1),
    }
}
