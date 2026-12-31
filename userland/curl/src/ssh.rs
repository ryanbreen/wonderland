//! sftp:// and scp://, over a session of SSH (RFC 4251).
use super::{
    body::{Cursor, PIECE},
    connect::{self, Cable, Connection, Place, Stream},
    console, date, ftp, message, meter,
    options::Options,
    output::{How, FULL},
    route, split,
    talk::URL,
    trace,
    transfer::{held, sending, transport, Counted, Try},
    Error, Result,
};
use bu_http::{
    auth::base64,
    url::{decode, Url},
    Paced,
};
use bu_ssh::{
    file::{File, Stuck},
    key, scp,
    sftp::{self, Attributes, Sftp},
    Agent, Key, Kind, Known, Login, Method, Offer, Session, Unproven, Verdict,
};
use std::{
    cell::Cell,
    ffi::OsStr,
    io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, net::UnixStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(crate) const DENIED: Error = (67, "Login denied");
const LAYER: Error = (79, "Error in the SSH layer");
pub(crate) const UNTRUSTED: Error = (60, "SSL peer certificate or SSH remote key was not OK");
const UNOPENED: Error = (2, "Failure establishing ssh session");
const REVOKED: Error = (
    60,
    "The key of the server is revoked in the known_hosts file",
);
const UNSENT: Error = (25, "failed to send file");
const UNSIZED: Error = (25, "SCP requires a known file size for upload");
const UNRECEIVED: Error = (78, "Failed to recv file");
const LINES: Error = (
    3,
    "A line end in the path of scp:// is not safe with each shell. Use sftp://",
);
const RANGELESS: Error = (
    33,
    "The server does not tell the size of the file, and this range needs it",
);

/// What a session goes over, with the socket below it.
struct Road {
    cable: Cable,
    line: Connection,
}
impl Road {
    /// Whether a tunnel on the way keeps some for which its window has no room.
    fn kept(&mut self) -> bool {
        self.line.at_once(|| self.cable.waits())
    }
}
impl Read for Road {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.cable.read(bytes)
    }
}
impl Write for Road {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.cable.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.cable.flush()
    }
}
impl bu_ssh::Stream for Road {
    fn read_now(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.line.at_once(|| self.cable.read(bytes))
    }
    fn write_now(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.rest_now()?;
        self.line.at_once(|| self.cable.dash(bytes))
    }
    fn rest_now(&mut self) -> io::Result<()> {
        // What a tunnel kept until its window grew can stay at the socket after that.
        match self.line.owes()? || self.kept() || self.line.owes()? {
            true => Err(io::ErrorKind::WouldBlock.into()),
            false => Ok(()),
        }
    }
    fn either(&mut self) -> io::Result<()> {
        // For a window of a tunnel, there is only something to read.
        let write = self.line.owes()? || !self.kept();
        self.line.either(write)
    }
}

/// What a session is used for.
enum Talk {
    Sftp(Box<Sftp<Session<Road>>>),
    Scp(Box<Session<Road>>),
}
/// The connection of a session, which can serve several transfers.
pub(crate) struct Kept {
    talk: Talk,
    cable: Cable,
    line: Connection,
    /// The directory after the login, with SFTP.
    home: Option<Vec<u8>>,
    key: Pass,
    id: u64,
    /// The name of the server in the URL.
    host: String,
    /// Whether the server learns that the session is over.
    farewell: bool,
}
/// Which transfers can share a session: those to one place with the same protocol,
/// login, and options about both.
#[derive(PartialEq)]
struct Pass {
    name: String,
    place: Place,
    login: (Vec<u8>, Vec<u8>),
    options: Vec<crate::options::Given>,
}
const SHAPE: &[&str] = &[
    "compressed-ssh",
    "haproxy-clientip",
    "haproxy-protocol",
    "hostpubmd5",
    "hostpubsha256",
    "insecure",
    "key",
    "pass",
    "pubkey",
];
impl Kept {
    fn fit(&mut self) -> bool {
        let cable = &mut self.cable;
        self.line.idle(|| cable.quiet())
    }
}
impl Drop for Kept {
    fn drop(&mut self) {
        if !self.farewell {
            return;
        }
        let soon = Instant::now().checked_add(Duration::from_secs(1));
        self.line.until(soon);
        match &mut self.talk {
            Talk::Sftp(sftp) => sftp.bye(),
            Talk::Scp(session) => session.bye(),
        }
    }
}

/// What a broken session comes to.
fn broken(error: bu_ssh::Error) -> Error {
    ended(LAYER, error)
}
/// The error `what`, with the reason that the session gave. A time limit stays one.
fn ended((status, what): Error, error: bu_ssh::Error) -> Error {
    let why = match error {
        bu_ssh::Error::Io(error) => match transport(error) {
            (55 | 56, why) => why.to_string(),
            error => return error,
        },
        error => error.to_string(),
    };
    message(status, format!("{what}: {why}"))
}
/// The error of a request, whose text begins with what failed.
fn refused(what: &str, error: sftp::Error) -> Error {
    match error {
        sftp::Error::Ssh(error) => broken(error),
        sftp::Error::Status(code) => message(status(code), format!("{what}: {}", sftp::text(code))),
    }
}
/// The status of this program for one of SFTP.
fn status(code: u32) -> u8 {
    match code {
        sftp::MISSING => 78,
        3 => 9,
        _ => LAYER.0,
    }
}
/// The error of a transfer that began.
fn halted(error: sftp::Error) -> Error {
    match error {
        sftp::Error::Ssh(error) => broken(error),
        sftp::Error::Status(_) => LAYER,
    }
}

/// A session with the server of a URL: one that waits, or a new one. The second
/// value tells which.
fn found(this: &mut Try, url: &Url, name: &str) -> Result<(Kept, bool)> {
    let opts = this.opts;
    let path = route::through(opts, url, name)?;
    this.info.proxied = !path.proxies.is_empty();
    let key = Pass {
        name: name.into(),
        place: Place::new(opts, url, path, !this.away)?,
        login: this.login(url)?.unwrap_or_default(),
        options: opts.uses(SHAPE).collect(),
    };
    let at = this.pool.3.iter().rposition(|kept| kept.key == key);
    if let Some(mut kept) = at.map(|at| this.pool.3.remove(at)) {
        if kept.fit() {
            trace::connection(kept.id);
            this.info.connection = Some(kept.id);
            let (name, host) = (name.to_ascii_uppercase(), &kept.host);
            trace::info(&format!(
                "Re-using existing {name}: connection with host {host}"
            ));
            kept.line.settle(opts, this.deadline);
            return Ok((kept, true));
        }
        kept.farewell = false;
    }
    let id = this.shared.connection();
    trace::connection(id);
    this.info.connection = Some(id);
    let mut head = Vec::new();
    let reached = connect::reach(
        opts,
        this.shared,
        url,
        &key.place.path,
        connect::Speech::Auto,
        this.deadline,
        &mut head,
        this.info,
    );
    ftp::tunneled(opts, &this.job.plan.dump, &head)?;
    let connect::Reached {
        wire,
        connection: line,
        name: host,
        ..
    } = reached?;
    let mut cable = Cable::new(wire);
    connect::introduce(opts, line.ends(), &mut cable)?;
    let host: String = String::from_utf8_lossy(&host).into();
    let (address, port) = &line.remote;
    let address = String::from_utf8_lossy(address);
    trace::info(&format!("Connected to {host} ({address}) port {port}"));
    let road = Road {
        cable: cable.clone(),
        line: line.clone(),
    };
    let session = enter(this, url, road, &key.login)?;
    let mut talk = match name {
        "sftp" => {
            let sftp = Sftp::new(session).map_err(|error| match error {
                sftp::Error::Ssh(error @ bu_ssh::Error::Refused(_)) => {
                    let text = format!("Failure initializing sftp session: {error}");
                    message(2, text)
                }
                error => halted(error),
            })?;
            Talk::Sftp(Box::new(sftp))
        }
        _ => {
            trace::info("SSH CONNECT phase done");
            Talk::Scp(Box::new(session))
        }
    };
    this.info.secure += this.info.hop.elapsed();
    // The time for connecting covers all of that.
    line.settle(opts, this.deadline);
    let home = match &mut talk {
        Talk::Sftp(sftp) => match sftp.real(b".") {
            Err(sftp::Error::Ssh(error)) => return Err(broken(error)),
            path => path.ok(),
        },
        Talk::Scp(_) => None,
    };
    let kept = Kept {
        talk,
        cable,
        line,
        home,
        key,
        id,
        host,
        farewell: false,
    };
    Ok((kept, false))
}

fn home(rest: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(rest))
}
/// Agree on keys, check the server, and log in.
fn enter(
    this: &Try,
    url: &Url,
    road: Road,
    (user, password): &(Vec<u8>, Vec<u8>),
) -> Result<Session<Road>> {
    let opts = this.opts;
    trace::info(&format!("User: '{}'", String::from_utf8_lossy(user)));
    let host = String::from_utf8_lossy(&url.host).into_owned();
    let bare = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'));
    let host = bare.unwrap_or(&host);
    let sums = (opts.get("hostpubmd5"), opts.get("hostpubsha256"));
    let pinned = sums.0.is_some() || sums.1.is_some();
    let mut offer = Offer::default();
    let mut known = None;
    // Whoever says which key it is, or that any will do, needs no file.
    if !pinned && !opts.has("insecure") {
        let file = home(".ssh/known_hosts").unwrap_or_default();
        let Ok(text) = std::fs::read(&file) else {
            console::detail("Couldn't find a known_hosts file");
            return Err((2, "Failed initialization"));
        };
        let hosts = known.insert(Known::read(&text));
        let kinds = hosts.kinds(host, url.port);
        let shown = file.display();
        match kinds.first() {
            Some(first) => {
                trace::info(&format!("Found host {host} in {shown}"));
                let names = match first {
                    Kind::Rsa => "rsa-sha2-256,rsa-sha2-512",
                    kind => kind.algorithms(),
                };
                trace::info(&format!("Set \"{names}\" as SSH hostkey type"));
            }
            None => trace::info(&format!("Did not find host {host} in {shown}")),
        }
        // A server that has none of these keys shows another one, and fails for it.
        let all = std::mem::take(&mut offer.hosts).into_iter();
        let others: Vec<_> = all.filter(|kind| !kinds.contains(kind)).collect();
        offer.hosts = [kinds, others].concat();
    }
    offer.packed = opts.has("compressed-ssh");
    let session = Unproven::open(road, offer).map_err(|error| ended(UNOPENED, error))?;
    let key = session.key();
    let verdict = known.map(|known| known.check(host, url.port, key));
    trusted(opts, key, sums, verdict)?;
    let mut login = session.accept();
    login.begin(user).map_err(broken)?;
    let ways = String::from_utf8_lossy(login.names()).into_owned();
    if login.inside() {
        trace::info("SSH user accepted with no authentication");
    } else {
        trace::info(&format!("SSH authentication methods available: {ways}"));
        prove(this, &mut login, password)?;
    }
    trace::info("Authentication complete");
    login.enter().ok_or(DENIED)
}
/// Check the key of the server against the sums that the user gave. Without any, it
/// has to be one of the known hosts, unless there was no look at those because of -k.
fn trusted(
    opts: &Options,
    key: &[u8],
    (md5, sha256): (Option<&[u8]>, Option<&[u8]>),
    verdict: Option<Verdict>,
) -> Result<()> {
    let text = |bytes: &[u8]| String::from_utf8_lossy(&base64(bytes)).into_owned();
    let shown = |sum: Option<&[u8]>| {
        sum.map_or("NULL".into(), |sum| {
            String::from_utf8_lossy(sum).into_owned()
        })
    };
    trace::info(&format!("SSH MD5 public key: {}", shown(md5)));
    trace::info(&format!("SSH SHA256 public key: {}", shown(sha256)));
    let unlike = |kind: &str, own: &str, want: Option<&[u8]>| {
        let text = format!(
            "Denied establishing ssh session: mismatch {kind} fingerprint. \
             Remote {own} is not equal to {}",
            shown(want)
        );
        Err(message(60, text))
    };
    if let Some(sum) = sha256 {
        let own = text(&bu_mac::digest("sha256", &[key]));
        trace::info(&format!("SSH SHA256 fingerprint: {own}"));
        let bare = |text: &[u8]| -> Vec<u8> {
            let end = text.iter().rposition(|b| *b != b'=').map_or(0, |at| at + 1);
            text[..end].to_vec()
        };
        if bare(own.as_bytes()) != bare(sum) {
            return unlike("sha256", &own, sha256);
        }
        trace::info("SHA256 checksum match");
    }
    if let Some(sum) = md5 {
        let own = bu_mac::hex(&bu_mac::digest("md5", &[key]));
        trace::info(&format!("SSH MD5 fingerprint: {own}"));
        if !own.as_bytes().eq_ignore_ascii_case(sum) {
            return unlike("md5", &own, md5);
        }
        trace::info("MD5 checksum match");
    }
    if md5.is_some() || sha256.is_some() {
        return Ok(());
    }
    let Some(verdict) = verdict else {
        return opts.has("insecure").then_some(()).ok_or(UNTRUSTED);
    };
    let (number, own) = match verdict {
        Verdict::Known => (0, text(key)),
        Verdict::Changed | Verdict::Revoked => (1, text(key)),
        Verdict::Unknown => (2, "<none>".into()),
    };
    trace::info(&format!("SSH host check: {number}, key: {own}"));
    match verdict {
        Verdict::Known => Ok(()),
        Verdict::Revoked => Err(REVOKED),
        Verdict::Changed | Verdict::Unknown => Err(UNTRUSTED),
    }
}

/// The key of a file, with the password of --pass if it is locked.
fn opened(text: Vec<u8>, password: Option<&[u8]>) -> std::result::Result<Key, Stuck> {
    let mut file = File::new(text);
    match (file.key(), password.filter(|own| !own.is_empty())) {
        (Err(Stuck::Passphrase), Some(password)) => {
            file.ready()?;
            file.open(password)
        }
        (key, _) => key,
    }
}
/// A private key for the login, from --key and --pubkey or from one of the usual
/// places. The error is a text for the trace, and whether the user should know.
fn private(opts: &Options) -> std::result::Result<Key, (String, bool)> {
    let usual = || {
        let names = ["id_rsa", "id_dsa"];
        let ours = names
            .iter()
            .filter_map(|name| home(&format!(".ssh/{name}")));
        let here = names.iter().map(PathBuf::from);
        ours.chain(here).find(|path| path.exists())
    };
    let path = match opts.get("key").filter(|name| !name.is_empty()) {
        Some(name) => PathBuf::from(OsStr::from_bytes(name)),
        None => usual().unwrap_or_default(),
    };
    let public = opts.get("pubkey").filter(|name| !name.is_empty());
    if let Some(name) = public {
        let name = String::from_utf8_lossy(name);
        trace::info(&format!("Using SSH public key file '{name}'"));
    }
    trace::info(&format!("Using SSH private key file '{}'", path.display()));
    let quiet = |text: &str| (text.to_string(), false);
    let mut wanted = None;
    if let Some(name) = public {
        let text = std::fs::read(OsStr::from_bytes(name));
        let text = text.map_err(|_| quiet("Unable to open public key file"))?;
        let own = key::line(&text).ok_or_else(|| quiet("Invalid public key file"))?;
        if !key::plain(&own) {
            let name = String::from_utf8_lossy(name);
            let kind = String::from_utf8_lossy(split(&text, b' ').0).into_owned();
            let text =
                format!("the public key {name} is of the kind {kind}, which is not supported");
            return Err((text, true));
        }
        wanted = Some(own);
    }
    let unread = |why: &str| {
        let text = match wanted {
            Some(_) => why.to_string(),
            None => format!("Unable to extract public key from private key file: {why}"),
        };
        (text, false)
    };
    let text = std::fs::read(&path).map_err(|_| unread("Unable to open private key file"))?;
    let key = opened(text, opts.get("pass")).map_err(|stuck| match stuck {
        Stuck::Form | Stuck::Passphrase => {
            unread("Wrong passphrase or invalid/unrecognized private key file format")
        }
        Stuck::Never(why) => (format!("the key {}: {why}", path.display()), true),
    })?;
    match wanted {
        Some(wanted) if wanted != key.public() => {
            Err(quiet("The public key is not the one of the private key"))
        }
        _ => Ok(key),
    }
}
/// Log in with a key, a password, a key of the agent, or the answer to what the
/// server asks, in this order.
fn prove(this: &Try, login: &mut Login<Road>, password: &[u8]) -> Result<()> {
    let mut why = None;
    if login.offers(Method::Key) {
        match private(this.opts) {
            Ok(key) => {
                login.key(&key).map_err(broken)?;
                trace::info(match login.inside() {
                    true => "Initialized SSH public key authentication",
                    false => {
                        "SSH public key authentication failed: \
                              Username/PublicKey combination invalid"
                    }
                });
            }
            Err((text, tell)) => {
                trace::info(&format!("SSH public key authentication failed: {text}"));
                why = Some(text).filter(|_| tell);
            }
        }
    }
    if !login.inside() && login.offers(Method::Password) {
        login.password(password).map_err(broken)?;
        if login.inside() {
            trace::info("Initialized password authentication");
        }
    }
    if !login.inside() && login.offers(Method::Key) {
        agent(this, login)?;
    }
    if !login.inside() && login.offers(Method::Interactive) {
        let mut answer = |_: &[u8]| password.to_vec();
        login.interactive(&mut answer).map_err(broken)?;
        if login.inside() {
            trace::info("Initialized keyboard interactive authentication");
        }
    }
    match why {
        _ if login.inside() => Ok(()),
        Some(why) => Err(message(DENIED.0, format!("{}: {why}", DENIED.1))),
        None => Err(DENIED),
    }
}
/// Log in with one of the keys that the agent of the user has.
fn agent(this: &Try, login: &mut Login<Road>) -> Result<()> {
    let path = std::env::var_os("SSH_AUTH_SOCK").filter(|path| !path.is_empty());
    let stream = path.and_then(|path| UnixStream::connect(Path::new(&path)).ok());
    let Some(stream) = stream else {
        trace::info("Failure connecting to agent");
        return Ok(());
    };
    // The agent can ask the user, who gets as long as the transfer does.
    let left = this
        .deadline
        .map(|end| end.saturating_duration_since(Instant::now()));
    let left = left.map(|left| left.max(Duration::from_millis(1)));
    let set = stream.set_read_timeout(left);
    set.and_then(|()| stream.set_write_timeout(left))
        .map_err(transport)?;
    let mut agent = Agent(stream);
    let Ok(keys) = agent.keys() else {
        trace::info("Failure requesting identities to agent");
        return Ok(());
    };
    for (key, comment) in keys {
        login.agent(&mut agent, &key).map_err(broken)?;
        if login.inside() {
            trace::info("Agent based authentication successful");
            break;
        }
        let comment = String::from_utf8_lossy(&comment);
        trace::info(&format!(
            "The server does not take the key {comment} of the agent"
        ));
        if !login.offers(Method::Key) {
            break;
        }
    }
    Ok(())
}

pub(crate) fn ssh(this: &mut Try, url: &Url, name: &str) -> Result<()> {
    /// The most sessions that wait for another transfer.
    const MOST: usize = 5;
    if name == "scp" && decode(url.path()).contains(&b'\n') {
        // No quotes keep all shells from taking what follows for another command.
        return Err(LINES);
    }
    let (mut kept, again) = found(this, url, name)?;
    this.info.reached = true;
    (this.info.remote, this.info.local) = kept.line.ends();
    this.info.ready = this.info.start.elapsed();
    this.info.entry = kept.home.clone();
    let path = decode(url.path());
    if path.contains(&0) {
        return Err(URL);
    }
    // What follows "/~/" begins at the home of the user, as a name without a slash
    // in front does.
    let place = match &path[..] {
        b"/~" | b"/~/" => b".",
        [b'/', b'~', b'/', rest @ ..] if name == "scp" => rest,
        [b'/', b'~', rest @ ..] if rest.starts_with(b"/") => {
            match rest.iter().position(|b| *b != b'/') {
                Some(start) => &rest[start..],
                None => b".",
            }
        }
        path => path,
    };
    let line = kept.line.clone();
    let mut heard = false;
    let result = match &mut kept.talk {
        Talk::Sftp(sftp) => files(this, sftp, &line, place, &mut heard),
        Talk::Scp(session) => copy(this, session, &line, place),
    };
    let lost = matches!(result, Err((79, text)) if text != LAYER.1 && text.starts_with(LAYER.1));
    if again && lost && !heard && this.info.size == 0 && this.info.uploaded == 0 {
        // The server ended the session just as this transfer came to it.
        trace::info("Connection died, retrying a fresh connect (retry count: 1)");
        drop(kept);
        return ssh(this, url, name);
    }
    if let Err((_, text)) = &result {
        this.info.ended = !lost && !matches!(result, Err((28, _)));
        if !this.info.ended {
            return result;
        }
        trace::info(text);
    }
    kept.farewell = true;
    let (id, host) = (kept.id, &kept.host);
    // What is left of a transfer that ended in the middle would come ahead of the
    // next one.
    let lasts = !matches!(result, Err(LAYER | (18 | 23 | 26 | 63, _)));
    trace::info(&match lasts {
        true => format!("Connection #{id} to host {host} left intact"),
        false => format!("closing connection #{id}"),
    });
    if lasts {
        let pool = &mut this.pool.3;
        if pool.len() == MOST {
            pool.remove(0);
        }
        pool.push(kept);
    }
    result
}

/// One transfer over SFTP. `heard` tells whether the server answered, or got a
/// command that it cannot get twice.
fn files(
    this: &mut Try,
    sftp: &mut Sftp<Session<Road>>,
    line: &Connection,
    path: &[u8],
    heard: &mut bool,
) -> Result<()> {
    let opts = this.opts;
    let quotes = |after: bool| {
        opts.all("quote")
            .filter_map(move |text| match text.first() {
                Some(b'-') => after.then(|| &text[1..]),
                // The original leaves these to FTP.
                Some(b'+') => None,
                _ => (!after).then_some(text),
            })
    };
    let mut first = true;
    for text in quotes(false) {
        if std::mem::take(&mut first) {
            trace::info("Sending quote commands");
        }
        *heard = true;
        quote(this, sftp, path, text)?;
    }
    if this.put {
        upload(this, sftp, line, path)?;
    } else if opts.has("head") {
        // The original looks no further than whether it is there.
        sftp.stat(path, true)
            .map_err(|error| refused("Could not open remote file for reading", error))?;
        this.sink.finish()?;
    } else if matches!(path, b"" | b".") || path.ends_with(b"/") {
        list(this, sftp, path)?;
    } else {
        download(this, sftp, path)?;
    }
    *heard = true;
    let mut first = true;
    for text in quotes(true) {
        if std::mem::take(&mut first) {
            trace::info("Sending quote commands");
        }
        quote(this, sftp, path, text)?;
    }
    Ok(())
}

/// The next word of a command. Quotes keep spaces in it, and a backslash between
/// them keeps the letter after it as it is.
fn word(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let text = text.trim_ascii_start();
    let (first, rest) = text.split_first()?;
    if !matches!(first, b'"' | b'\'') {
        let end = text.iter().position(u8::is_ascii_whitespace);
        let (word, rest) = text.split_at(end.unwrap_or(text.len()));
        return Some((word.to_vec(), rest));
    }
    let mut word = Vec::new();
    let mut letters = rest.iter();
    loop {
        match letters.next()? {
            b'\\' => word.push(*letters.next()?),
            b if b == first => return Some((word, letters.as_slice())),
            b => word.push(*b),
        }
    }
}
/// Do what a command of -Q says.
fn quote(this: &mut Try, sftp: &mut Sftp<Session<Road>>, path: &[u8], text: &[u8]) -> Result<()> {
    let fail = |text: String| Err(message(21, text));
    // A star lets the command fail.
    let (free, text) = match text.strip_prefix(b"*") {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    if text.eq_ignore_ascii_case(b"pwd") {
        trace::asked(b"PWD\n");
        let whole = match path.first() {
            Some(b'/') => path.to_vec(),
            _ => {
                let home = this.info.entry.as_deref().unwrap_or_default();
                let below = if path == b"." { b"" } else { path };
                [home, b"/", below].concat()
            }
        };
        let line = [b"257 \"", &whole[..], b"\" is current directory.\n"].concat();
        header(this, &line)?;
        trace::answered(&line);
        return Ok(());
    }
    let shown = |text: &[u8]| String::from_utf8_lossy(text).into_owned();
    let end = text.iter().position(|b| *b == b' ').unwrap_or(text.len());
    let (verb, rest) = text.split_at(end);
    let Ok(name) = std::str::from_utf8(verb) else {
        return fail("Unknown SFTP command".into());
    };
    let count = match name {
        "atime" | "chgrp" | "chmod" | "chown" | "ln" | "mtime" | "rename" | "symlink" => 2,
        "mkdir" | "rm" | "rmdir" | "statvfs" => 1,
        _ => return fail("Unknown SFTP command".into()),
    };
    let Some((one, rest)) = word(rest) else {
        return fail(format!(
            "Syntax error: Bad first parameter to '{}'",
            shown(text)
        ));
    };
    let two = match count {
        2 => match word(rest) {
            Some((two, _)) => two,
            None => {
                let name = if matches!(name, "ln" | "symlink") {
                    "ln/symlink"
                } else {
                    name
                };
                let name = if name.starts_with("ch") {
                    &shown(text)
                } else {
                    name
                };
                return fail(format!("Syntax error in {name}: Bad second parameter"));
            }
        },
        _ => Vec::new(),
    };
    let digits = |text: &[u8], base| {
        let text = std::str::from_utf8(text).ok()?;
        let plain = text.bytes().all(|b| b.is_ascii_digit());
        u32::from_str_radix(text, base).ok().filter(|_| plain)
    };
    let mut new = Attributes::default();
    let verb = if name == "ln" { "symlink" } else { name };
    let (mut looks, mut what) = (false, format!("{verb} command failed"));
    let mut told = None;
    match name {
        "chmod" => match digits(&one, 8).filter(|mode| *mode <= 0o7777) {
            Some(mode) => new.mode = Some(mode),
            None => return fail("Syntax error: chmod permissions not a number".into()),
        },
        "chown" | "chgrp" => {
            looks = true;
            let Some(id) = digits(&one, 10) else {
                let id = if name == "chown" { "uid" } else { "gid" };
                return fail(format!("Syntax error: {name} {id} not a number"));
            };
            new.owner = Some((id, id));
        }
        "atime" | "mtime" => {
            looks = true;
            let time = date::read(&one).and_then(|time| u32::try_from(time).ok());
            let Some(time) = time else {
                return fail(format!("incorrect date format for {name}"));
            };
            new.times = Some((time, time));
        }
        _ => {}
    }
    let mut run = || match name {
        "mkdir" => sftp.make_dir(&one, 0o755),
        "rm" => sftp.remove(&one),
        "rmdir" => sftp.remove_dir(&one),
        "rename" => sftp.rename(&one, &two),
        "ln" | "symlink" => sftp.link(&one, &two),
        "statvfs" => {
            let numbers = sftp.space(&one)?;
            let mut text = "statvfs:\n".to_string();
            for (name, number) in sftp::SPACES.iter().zip(numbers) {
                text += &format!("{name}: {number}\n");
            }
            told = Some(text);
            Ok(())
        }
        _ => {
            if looks {
                // The other one of the two stays as it is.
                what = "Attempt to get SFTP stats failed".into();
                let old = sftp.stat(&two, true)?;
                let own = old.owner.unwrap_or_default();
                new.owner = new.owner.map(|(id, _)| match name {
                    "chown" => (id, own.1),
                    _ => (own.0, id),
                });
                let own = old.times.unwrap_or_default();
                new.times = new.times.map(|(time, _)| match name {
                    "atime" => (time, own.1),
                    _ => (own.0, time),
                });
            }
            what = "Attempt to set SFTP stats failed".into();
            sftp.set(&two, &new)
        }
    };
    match run() {
        Err(sftp::Error::Status(code)) if !free => {
            return fail(format!("{what}: {}", sftp::text(code)));
        }
        Err(sftp::Error::Ssh(error)) => return Err(broken(error)),
        _ => {}
    }
    match told {
        Some(text) => header(this, text.as_bytes()),
        None => Ok(()),
    }
}
/// Give -D what stands for a header.
fn header(this: &mut Try, text: &[u8]) -> Result<()> {
    match &mut *held(&this.job.plan.dump) {
        Some(file) => file.write_all(text).map_err(|_| FULL),
        None => Ok(()),
    }
}

/// The first byte of -r, and how many follow, if there is an end. The original
/// takes what it can read and makes no error of the rest. None if this needs a size
/// that no one knows.
fn range(text: &[u8], size: Option<u64>) -> Option<(u64, Option<u64>)> {
    let number = |text: &[u8]| {
        let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
        std::str::from_utf8(&text[..digits])
            .ok()?
            .parse::<u64>()
            .ok()
    };
    let (first, last) = split(text, b'-');
    match (number(first), number(last)) {
        (None, last) => {
            let size = size?;
            let count = last.unwrap_or(size.saturating_sub(1)).min(size);
            Some((size - count, Some(count)))
        }
        (Some(first), last) => {
            let whole = size.map(|size| size.saturating_sub(1));
            let last = last.into_iter().chain(whole).min();
            let count = last.map(|last| last.saturating_add(1).saturating_sub(first));
            Some((first, count))
        }
    }
}
/// Give a body to the output as it comes.
fn receive(this: &mut Try, mut piece: impl FnMut() -> Result<Vec<u8>>) -> Result<u64> {
    let opts = this.opts;
    let written = Cell::new(0);
    let counted = Counted::new(&mut *this.sink, opts, &written);
    let mut paced = Paced::new(counted, opts.size("limit-rate"), this.deadline)
        .since(this.info.start)
        .whole();
    let result = loop {
        let bytes = match piece() {
            Ok(bytes) if bytes.is_empty() => break Ok(()),
            Ok(bytes) => bytes,
            Err(error) => break Err(error),
        };
        if written.get() == 0 {
            this.info.first = this.info.start.elapsed();
        }
        trace::got(&bytes);
        meter::got(bytes.len());
        if let Err(error) = paced.write_all(&bytes) {
            break Err(this.sink.cause(transport(error)));
        }
    };
    this.info.size = written.get();
    result.map(|()| written.get())
}
fn download(this: &mut Try, sftp: &mut Sftp<Session<Road>>, path: &[u8]) -> Result<()> {
    const WHAT: &str = "Could not open remote file for reading";
    let offset = match this.sink.how {
        How::Resume(offset) => offset,
        _ => 0,
    };
    let text = this.opts.get("range");
    let begin = text.and_then(|text| range(text, None));
    let begin = begin.map_or(offset, |(first, _)| first);
    let looked = sftp.look(path, begin);
    let (mut file, known) = looked.map_err(|error| refused(WHAT, error))?;
    this.info.modified = known.times.map(|(_, time)| time.into());
    // A size of 0 can also stand for one that the server does not know.
    let size = known.size.filter(|size| *size > 0);
    let (mut from, mut most) = (0, size);
    let beyond = |offset, size| {
        let text = format!("Offset ({offset}) was beyond file size ({size})");
        Err(message(36, text))
    };
    let guessed = file.guessed;
    if let Some(text) = text {
        let Some(part) = range(text, size) else {
            // An empty file has no bytes to choose from.
            file.choose(0, Some(1)).map_err(halted)?;
            let bytes = file.piece().map_err(halted)?;
            file.close().map_err(halted)?;
            return match bytes.is_empty() {
                true => this.sink.finish(),
                false => Err(RANGELESS),
            };
        };
        (from, most) = part;
    } else if offset > 0 {
        (from, most) = (offset, size.map(|size| size.saturating_sub(offset)));
    }
    let past = size.filter(|size| from > *size);
    if let Some(size) = past.filter(|_| !guessed) {
        return file.close().map_err(halted).and(beyond(from, size));
    }
    // Without a size, no one knows whether there is as much as was asked for.
    let expected = most.filter(|_| size.is_some() && past.is_none());
    if let Some(size) = size.filter(|_| guessed) {
        // The open file can be longer than the one that is at its path now, so what was
        // asked for counts, and not where that one ends.
        let plain = text.map(|text| range(text, None));
        if let Some(None) = plain {
            // This part is as far from the end as it says only if that is the end.
            let ends = file.ends(size);
            if !ends.map_err(halted)? {
                return file.close().map_err(halted).and(Err(RANGELESS));
            }
        } else {
            most = plain.flatten().and_then(|(_, most)| most);
        }
    }
    this.info.expected = expected;
    meter::expect(expected);
    const WHOLE: &str = "File already completely downloaded";
    if most == Some(0) {
        trace::info(WHOLE);
        file.close().map_err(halted)?;
        this.sink.same()?;
        return this.sink.finish();
    }
    file.choose(from, most).map_err(halted)?;
    let count = receive(this, || file.piece().map_err(halted))?;
    file.close().map_err(halted)?;
    if count == 0 {
        let empty = known.size.filter(|size| *size == 0 && offset > 0);
        if let Some(size) = past.or(empty) {
            return beyond(from.max(offset), size);
        }
    }
    if let Some(left) = expected
        .and_then(|all| all.checked_sub(count))
        .filter(|left| *left > 0)
    {
        let text = format!("transfer closed with {left} bytes remaining to read");
        return Err(message(18, text));
    }
    if count == 0 && expected == Some(0) {
        trace::info(WHOLE);
        this.sink.same()?;
    }
    this.sink.finish()
}
fn list(this: &mut Try, sftp: &mut Sftp<Session<Road>>, path: &[u8]) -> Result<()> {
    const WHAT: &str = "Could not open directory for reading";
    let names = this.opts.has("list-only");
    let handle = sftp.open_dir(path).map_err(|error| refused(WHAT, error))?;
    let piece = || {
        let mut lines = Vec::new();
        for entry in sftp.entries(&handle).map_err(halted)? {
            if names {
                lines.extend(&entry.name);
            } else {
                lines.extend(&entry.long);
                if entry.attributes.is_link() {
                    let whole = [if path == b"." { b"" } else { path }, &entry.name].concat();
                    match sftp.read_link(&whole) {
                        Ok(target) => lines.extend([b" -> ", &target[..]].concat()),
                        Err(sftp::Error::Ssh(error)) => return Err(broken(error)),
                        Err(_) => {}
                    }
                }
            }
            lines.push(b'\n');
        }
        Ok(lines)
    };
    receive(this, piece)?;
    sftp.close(handle).map_err(halted)?;
    this.sink.finish()
}

/// Send a body as it comes. `write` gets the parts of it, and none when the next
/// one can take its time.
fn send(
    this: &mut Try,
    line: &Connection,
    mut source: Cursor,
    write: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    /// What `write` gives as a `Write`, which keeps its error.
    struct Out<'a>(
        &'a mut dyn FnMut(&[u8]) -> Result<()>,
        &'a Cell<Option<Error>>,
    );
    impl Out<'_> {
        fn give(&mut self, bytes: &[u8]) -> io::Result<usize> {
            (self.0)(bytes).map_err(|error| {
                self.1.set(Some(error));
                io::Error::other(error.1)
            })?;
            Ok(bytes.len())
        }
    }
    impl Write for Out<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.give(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.give(&[]).map(|_| ())
        }
    }
    meter::upload(source.left());
    let own = Cell::new(None);
    let sending = |error| own.take().unwrap_or_else(|| sending(error));
    let out = Out(write, &own);
    let mut paced =
        Paced::new(out, this.opts.size("limit-rate"), this.deadline).since(this.info.start);
    loop {
        if let Some(flow) = source.awaits() {
            paced.flush().map_err(sending)?;
            line.attend(flow).map_err(sending)?;
        }
        let piece = source.next(PIECE).map_err(sending)?;
        let piece = &piece[..piece.len().min(PIECE)];
        if piece.is_empty() {
            break;
        }
        paced.write_all(piece).map_err(sending)?;
        trace::sent(piece);
        meter::sent(piece.len());
        let count = piece.len();
        source.consume(count);
        this.info.uploaded += count as u64;
        this.info.asked = this.info.uploaded;
    }
    let count = source.at();
    trace::info(&format!("upload completely sent off: {count} bytes"));
    Ok(())
}
fn mode(opts: &Options) -> u32 {
    let text = opts.get("create-file-mode");
    let text = text.and_then(|text| std::str::from_utf8(text).ok());
    text.and_then(|text| u32::from_str_radix(text, 8).ok())
        .unwrap_or(0o644)
}
fn upload(
    this: &mut Try,
    sftp: &mut Sftp<Session<Road>>,
    line: &Connection,
    path: &[u8],
) -> Result<()> {
    let opts = this.opts;
    let body = this.body.map(|body| body.bytes.clone()).unwrap_or_default();
    let asks = opts.get("continue-at") == Some(b"-");
    let mut offset = match this.sink.how {
        How::Resume(offset) => offset,
        _ => 0,
    };
    const WHAT: &str = "Could not learn how much of the upload the server has";
    if asks {
        // The rest goes behind what the server has. Starting over is only for a
        // file that is not there, as another one could lose what it has.
        offset = match sftp.stat(path, true) {
            Ok(known) => known
                .size
                .ok_or_else(|| message(LAYER.0, format!("{WHAT}: no size")))?,
            Err(sftp::Error::Status(sftp::MISSING)) => 0,
            Err(error) => return Err(refused(WHAT, error)),
        };
        if offset > 0 && body.known().is_some_and(|size| size <= offset) {
            trace::info("File already completely uploaded");
            return this.sink.finish();
        }
    }
    let how = sftp::WRITES
        | match (opts.has("append") || asks && offset == 0, offset) {
            (true, _) => sftp::CREATES | sftp::APPENDS,
            (_, 0) => sftp::CREATES | sftp::EMPTIES,
            // As in the original, the rest goes to the end, wherever that is.
            _ => sftp::APPENDS,
        };
    let mode = Some(mode(opts));
    let handle = match sftp.open(path, how, mode) {
        Err(sftp::Error::Status(sftp::MISSING)) if opts.has("ftp-create-dirs") => {
            let ends = (1..path.len()).filter(|at| path[*at] == b'/');
            for end in ends {
                match sftp.make_dir(&path[..end], 0o755) {
                    // One that is there is no failure, and the file tells about others.
                    Ok(()) | Err(sftp::Error::Status(_)) => {}
                    Err(sftp::Error::Ssh(error)) => return Err(broken(error)),
                }
            }
            sftp.open(path, how, mode)
        }
        handle => handle,
    };
    let handle = handle.map_err(|error| match error {
        sftp::Error::Ssh(error) => broken(error),
        sftp::Error::Status(code) => {
            let text = format!("Upload failed: {} ({code}/-31)", sftp::text(code));
            message(status(code), text)
        }
    })?;
    let rest = if asks {
        // Another file can have come to this path since then.
        let (known, guessed) = sftp.known(&handle, path).map_err(halted)?;
        let no = |why| Err(message(LAYER.0, format!("{WHAT}: {why}")));
        match known.size {
            // The open file can be the one before or the one after.
            Some(size) if guessed && size != offset => no("the file changed"),
            None if offset > 0 => no("no size"),
            size => {
                offset = size.unwrap_or(0);
                Ok(body.behind(offset))
            }
        }
    } else {
        Ok(body.after(offset))
    };
    let rest = match rest.and_then(|rest| rest.begin().map(|()| rest)) {
        Ok(rest) => rest,
        // The session can go on without this file.
        Err(error) => return sftp.close(handle).map_err(halted).and(Err(error)),
    };
    let source = Cursor::new(rest);
    let mut file = sftp.upload(handle, offset);
    let result = send(this, line, source, &mut |bytes| {
        let done = match bytes {
            [] => file.flush(),
            bytes => file.write(bytes),
        };
        done.map_err(halted)
    });
    let closed = file.close();
    result?;
    closed.map_err(halted)?;
    this.sink.finish()
}

/// One transfer with scp. The original has no use for most options here.
fn copy(this: &mut Try, session: &mut Session<Road>, line: &Connection, path: &[u8]) -> Result<()> {
    let opts = this.opts;
    let failed = |error, other: Error| match error {
        scp::Failed::Ssh(error) => broken(error),
        scp::Failed::Said(text) => {
            // What the program says is for the eyes of the user.
            trace::note(&text);
            other
        }
    };
    if this.put {
        let body = this.body.map(|body| body.bytes.clone()).unwrap_or_default();
        let size = body
            .known()
            .filter(|_| body.flow().is_none())
            .ok_or(UNSIZED)?;
        let mut file =
            scp::upload(session, path, mode(opts), size).map_err(|error| failed(error, UNSENT))?;
        let result = send(this, line, Cursor::new(body), &mut |bytes| {
            let done = match bytes {
                [] => file.flush(),
                bytes => file.write(bytes),
            };
            done.map_err(broken)
        });
        let closed = file.close();
        result?;
        closed.map_err(|error| failed(error, UNSENT))?;
        return this.sink.finish();
    }
    let mut file = scp::download(session, path).map_err(|error| failed(error, UNRECEIVED))?;
    if opts.has("head") {
        file.close().map_err(|error| failed(error, UNRECEIVED))?;
        return this.sink.finish();
    }
    this.info.expected = Some(file.size);
    meter::expect(Some(file.size));
    let result = receive(this, || file.piece().map_err(broken));
    if let Err((79, _)) = result {
        let left = file.size - this.info.size;
        let text = format!("end of response with {left} bytes missing");
        return Err(message(18, text));
    }
    result?;
    file.close().map_err(|error| failed(error, UNRECEIVED))?;
    this.sink.finish()
}

#[test]
fn words() {
    for (text, want) in [
        ("a b", Some(("a", " b"))),
        ("  a", Some(("a", ""))),
        ("\"a \\\"b\"c", Some(("a \"b", "c"))),
        ("'a\\'b' c", Some(("a'b", " c"))),
        ("a\\ b", Some(("a\\", " b"))),
        ("\"a", None),
        (" ", None),
    ] {
        let want = want.map(|(word, rest)| (word.as_bytes().to_vec(), rest.as_bytes()));
        assert_eq!(word(text.as_bytes()), want, "{text}");
    }
}
#[test]
fn ranges() {
    for (text, want) in [
        ("0-2", (0, 3)),
        ("2-", (2, 4)),
        ("-2", (4, 2)),
        ("-9", (0, 6)),
        ("3-99", (3, 3)),
        ("9-", (9, 0)),
        ("5-1", (5, 0)),
        ("x", (1, 5)),
    ] {
        let want = Some((want.0, Some(want.1)));
        assert_eq!(range(text.as_bytes(), Some(6)), want, "{text}");
    }
    for (text, want) in [
        ("3-99", Some((3, Some(97)))),
        ("9-", Some((9, None))),
        ("-2", None),
    ] {
        assert_eq!(range(text.as_bytes(), None), want, "{text}");
    }
}

/// Two ends of a connection that has room for little.
#[cfg(test)]
fn narrow() -> (UnixStream, UnixStream) {
    use bu_sys::socket::{set, Setting};
    use std::os::fd::AsFd;
    let (near, far) = UnixStream::pair().unwrap();
    for end in [&near, &far] {
        set(end.as_fd(), Setting::SendBuffer, 4096).unwrap();
    }
    (near, far)
}
#[test]
fn what_does_not_go_out_at_once_goes_first_later() {
    let (near, mut far) = narrow();
    let soon = Instant::now() + Duration::from_secs(60);
    let mut line = Connection::lone(near, Some(soon));
    let bytes: Vec<u8> = (0..100_000u32).map(|n| (n % 251) as u8).collect();
    let mut all = Vec::new();
    while !line.owes().unwrap() {
        assert_eq!(
            line.at_once(|| line.clone().write(&bytes)).unwrap(),
            bytes.len()
        );
        all.extend(&bytes);
    }
    let error = line.write(b"ahead").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    let total = all.len();
    let reader = std::thread::spawn(move || {
        let mut came = vec![0; total + 5];
        far.read_exact(&mut came).unwrap();
        came
    });
    while line.owes().unwrap() {
        line.either(true).unwrap();
    }
    line.write_all(b"after").unwrap();
    all.extend(b"after");
    assert!(reader.join().unwrap() == all);
}
/// What the server with TLS has below it.
#[cfg(test)]
struct Below(UnixStream);
#[cfg(test)]
impl Read for Below {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}
#[cfg(test)]
impl Write for Below {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[cfg(test)]
impl bu_tls::fixture::Local for Below {
    fn local(&self) -> io::Result<bool> {
        Ok(true)
    }
}
/// A server with TLS that reads nothing while it writes.
#[cfg(test)]
struct Busy {
    tls: bu_tls::fixture::Server<Below>,
    line: UnixStream,
    /// The rest of a record.
    came: io::Cursor<Vec<u8>>,
}
#[cfg(test)]
impl Read for Busy {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.came.position() == self.came.get_ref().len() as u64 {
            let mut record = vec![0; 1 << 15];
            let size = self.tls.read(&mut record)?;
            record.truncate(size);
            self.came = io::Cursor::new(record);
        }
        self.came.read(bytes)
    }
}
#[cfg(test)]
impl Write for Busy {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.tls.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tls.flush()
    }
}
#[cfg(test)]
impl bu_ssh::Stream for Busy {
    fn read_now(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        use bu_sys::accounts::session::{wait_ready, Ready};
        use std::os::fd::AsFd;
        let ready = &mut [Ready::new(self.line.as_fd(), true, false)];
        let has = self.came.position() < self.came.get_ref().len() as u64;
        match has || wait_ready(ready, Some(Duration::ZERO))? > 0 {
            true => self.read(bytes),
            false => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
    fn write_now(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write(bytes)
    }
    fn either(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn new_keys_inside_tls_while_both_ends_write() {
    const COUNT: u32 = 60;
    const LIMIT: u64 = 300 << 10;
    let (near, far) = narrow();
    let soon = Some(Duration::from_secs(60));
    far.set_read_timeout(soon).unwrap();
    far.set_write_timeout(soon).unwrap();
    let server = std::thread::spawn(move || {
        let line = far.try_clone().unwrap();
        let tls = bu_tls::fixture::accept(Below(far), &bu_tls::fixture::Site::default()).unwrap();
        let came = io::Cursor::default();
        bu_ssh::fixture::crowd(Busy { tls, line, came }, true, COUNT, LIMIT)
    });
    let line = Connection::lone(near, soon.map(|time| Instant::now() + time));
    let settings = bu_tls::Settings {
        trust: bu_tls::Trust::Anyone,
        ..Default::default()
    };
    let wire: connect::Wire = Box::new(line.clone());
    let tls = bu_tls::Client::connect(wire, b"localhost", &settings).unwrap();
    let cable = Cable::new(Box::new(tls));
    let rounds = bu_ssh::fixture::crowd(Road { cable, line }, false, COUNT, LIMIT);
    assert_eq!(server.join().unwrap().unwrap(), rounds.unwrap());
}
