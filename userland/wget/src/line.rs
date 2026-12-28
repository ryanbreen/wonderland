//! The connection of a request: the addresses of a name, TLS, a proxy, and a
//! server that takes another request after the reply.
use super::*;
use bu_http::{auth::Login, Request, Response};
use bu_inet::Family;
use bu_sys::socket;
use bu_tls::{
    pin, Authorities, Client, Doubts, Fault, Identity, IdentityError, KeyLog, Revocations, Session,
    Settings, Trust, Version, Watch,
};
use priority::Refusal;
use progress::Meter;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    io::ErrorKind::{
        ConnectionRefused, HostUnreachable, InvalidData, NetworkUnreachable, TimedOut, Unsupported,
        WouldBlock,
    },
    net::SocketAddr,
    os::fd::AsFd,
    sync::{mpsc, Arc},
    thread,
};
use warc::Tape;

/// What the options say about TLS.
#[derive(Default)]
pub(super) struct Security {
    /// --no-check-certificate, and whether it warns.
    pub insecure: bool,
    pub quiet: bool,
    pub authority: Option<OsString>,
    pub directory: Option<OsString>,
    /// What those two give, once a connection needed it.
    pub roots: OnceCell<Option<Authorities>>,
    /// The file with a certificate, and whether it is DER.
    pub certificate: (Option<OsString>, bool),
    pub key: (Option<OsString>, bool),
    pub protocol: Protocol,
    pub ciphers: Option<OsString>,
    /// --crl-file, and what is in it.
    pub revoked: Option<OsString>,
    pub lists: OnceCell<Revocations>,
    pub pin: Option<OsString>,
}
/// The versions of TLS that --secure-protocol leaves.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Protocol {
    /// From TLS 1.2 up.
    #[default]
    Any,
    /// From an older version up, which is weak and takes its name.
    Old(Version),
    /// The same, without the key exchange that the key of a certificate opens.
    Secret,
    Newest,
    /// SSL, which no program should speak.
    Never,
}
impl Protocol {
    pub fn read(name: &[u8]) -> Option<Self> {
        Some(match &name.to_ascii_lowercase()[..] {
            b"auto" | b"tlsv1_2" => Self::Any,
            b"tlsv1" => Self::Old(Version::Tls10),
            b"tlsv1_1" => Self::Old(Version::Tls11),
            b"pfs" => Self::Secret,
            b"tlsv1_3" => Self::Newest,
            b"sslv2" | b"sslv3" => Self::Never,
            _ => return None,
        })
    }
}

/// How a connection comes to speak TLS.
#[derive(Default)]
pub(super) struct Way<'a> {
    /// It is one of FTP, where the log has other words around the reasons.
    pub ftp: bool,
    /// What to take up again.
    pub session: Option<Session>,
    pub watch: Option<Arc<dyn Watch>>,
    /// What was wrong with the certificate of the last connection. A session that
    /// goes on shows none, and the user hears of it again.
    pub doubt: Option<&'a Cell<Doubts>>,
}

/// Whether a key is one of those of --pinnedpubkey: hashes with semicolons
/// between them, or the name of a file.
fn known(opt: &Options, pin: &[u8], key: &[u8]) -> bool {
    if !pin.starts_with(b"sha256//") {
        return pin::matches(pin, key);
    }
    pin.split(|b| *b == b';').any(|one| {
        let Some(hash) = one.strip_prefix(b"sha256//") else {
            return false;
        };
        let size = hash.len() / 4 * 3 - hash.iter().rev().take_while(|b| **b == b'=').count();
        if hash.len() % 4 == 0 && size != 32 {
            let hash = bu_quote::locale(OsStr::from_bytes(hash));
            opt.say(format_args!(
                "Skipping key with wrong size ({size}/32): {hash}\n"
            ));
        }
        pin::matches(one, key)
    })
}

/// Whether a time limit passed.
pub(super) fn passed(error: &io::Error) -> bool {
    matches!(error.kind(), WouldBlock | TimedOut)
}
/// The words for an error of a connection. A limit that passed has one name
/// for reads and for connections.
pub(super) fn reason(error: &io::Error) -> String {
    if passed(error) {
        "Connection timed out".into()
    } else {
        bu_inet::reason(error)
    }
}

trait Stream: Read + Write {
    /// Whether nothing waits on the socket, which does not block now, that the
    /// next request would take for its reply.
    fn quiet(&mut self) -> bool;
}
impl Stream for TcpStream {
    fn quiet(&mut self) -> bool {
        self.read(&mut [0]).is_err_and(|e| e.kind() == WouldBlock)
    }
}
impl Stream for Client<TcpStream> {
    fn quiet(&mut self) -> bool {
        Client::quiet(self)
    }
}

impl Security {
    /// The authorities of --ca-certificate and --ca-directory. None leaves it
    /// to the system, also for a file that has none, but never when there is a
    /// directory, which stands in for the system's even without an authority.
    pub fn authorities(&self, opt: &Options) -> Option<Authorities> {
        let mut roots = None;
        if let Some(name) = &self.directory {
            if !name.is_empty() && std::fs::read_dir(name).is_err() {
                let name = name.to_string_lossy();
                opt.note(format_args!("ERROR: Cannot open directory {name}.\n"));
            }
            roots = Some(Authorities::directory(Path::new(name)));
        }
        if let Some(name) = &self.authority {
            let text = std::fs::read(name);
            let code = if text.is_ok() { 0 } else { -64 };
            match text.ok().and_then(|text| Authorities::issuers(&text)) {
                Some(more) => {
                    let name = name.to_string_lossy();
                    opt.say(format_args!("Loaded CA certificate '{name}'\n"));
                    roots.get_or_insert_default().join(more)
                }
                None => {
                    let name = name.to_string_lossy();
                    opt.note(format_args!(
                        "ERROR: Failed to open cert {name}: ({code}).\n"
                    ));
                }
            }
        }
        roots
    }
    /// The certificate and the key to show. Either file can hold both.
    fn identity(&self) -> std::result::Result<Option<Identity>, String> {
        let given = |(name, der): &'_ (Option<OsString>, bool)| Some((name.clone()?, *der));
        let key = given(&self.key);
        let Some((chain, chain_der)) = given(&self.certificate).or(key.clone()) else {
            return Ok(None);
        };
        let (secret, secret_der) = key.unwrap_or_else(|| (chain.clone(), chain_der));
        let failed = |what: &str, name: &OsString| {
            format!("cannot use the {what} in {}", bu_quote::locale(name))
        };
        let read = |what: &str, name: &OsString, der: bool| {
            let data = std::fs::read(name).ok();
            // A DER file starts with the tag of a sequence.
            let data = data.filter(|data| (data.first() == Some(&48)) == der);
            data.ok_or_else(|| failed(what, name))
        };
        let certificates = read("certificate", &chain, chain_der)?;
        let private = read("private key", &secret, secret_der)?;
        let own = Identity::read(&certificates, &private);
        if own.as_ref().is_ok_and(Identity::weak) {
            return Err(failed("certificate", &chain));
        }
        own.map(Some).map_err(|error| match error {
            IdentityError::Certificate => failed("certificate", &chain),
            IdentityError::Key => failed("private key", &secret),
            IdentityError::Encrypted => format!(
                "the private key in {} has a password",
                bu_quote::locale(&secret)
            ),
            IdentityError::Mismatch => "the private key belongs to another certificate".into(),
        })
    }
    /// Read the authorities and --crl-file, before the first connection that
    /// needs them.
    pub fn ready(&self, opt: &Options) -> Result<()> {
        self.roots.get_or_init(|| self.authorities(opt));
        let Some(name) = self.revoked.as_ref().filter(|_| self.lists.get().is_none()) else {
            return Ok(());
        };
        let shown = name.to_string_lossy();
        let text = std::fs::read(name);
        let code = if text.is_ok() { -34 } else { -64 };
        let Some(lists) = text.ok().and_then(|text| Revocations::read(&text)) else {
            opt.note(format_args!(
                "ERROR: Failed to load CRL file '{shown}': ({code})\n\
                 Disabling SSL due to encountered errors.\n"
            ));
            return Err(told(1));
        };
        opt.say(format_args!("Loaded CRL file '{shown}'\n"));
        let _ = self.lists.set(lists);
        Ok(())
    }
    /// Speak TLS on a connection.
    pub fn wrap(
        &self,
        opt: &Options,
        tcp: TcpStream,
        host: &[u8],
        way: Way,
    ) -> Result<(TcpStream, Client<TcpStream>)> {
        let end = |text: String, code: u8| {
            opt.note(format_args!("{text}\n"));
            if !way.ftp {
                opt.note(format_args!("Unable to establish SSL connection.\n"));
            }
            told(code)
        };
        let fail = |text: &dyn std::fmt::Display, code| end(format!("wget: {text}"), code);
        let oldest = match self.protocol {
            Protocol::Any | Protocol::Secret => Version::Tls12,
            Protocol::Old(version) => version,
            Protocol::Newest => Version::Tls13,
            Protocol::Never => {
                let text = "GnuTLS: No or insufficient priorities were set.";
                return Err(end(text.into(), 4));
            }
        };
        self.ready(opt)?;
        let ciphers = self.ciphers.as_ref();
        let priority = ciphers.map(|text| priority::read(text.as_bytes()));
        let refuse = |text: &str| end(format!("GnuTLS: {text}"), 4);
        let priority = priority.transpose().map_err(|refusal| {
            refuse(match refusal {
                Refusal::Strict => {
                    return fail(&"--ciphers wants a check that is not supported", 5);
                }
                Refusal::Invalid => "The request is invalid.",
                Refusal::Empty => "No or insufficient priorities were set.",
            })
        })?;
        // A string takes the place of --secure-protocol, whose PFS is one too.
        let secret = match self.protocol {
            Protocol::Secret if priority.is_none() => priority::read(b"PFS").ok(),
            _ => None,
        };
        let identity = self.identity().map_err(|text| fail(&text, 5))?;
        let lax = self.insecure && self.quiet;
        let doubt = Cell::new(Doubts::default());
        let trust = match self.roots.get() {
            _ if lax => Trust::Anyone,
            Some(Some(roots)) => Trust::Only(roots),
            _ => Trust::System,
        };
        let settings = Settings {
            // No request goes out before the doubts and the key of the
            // certificate were looked at, below.
            trust: Trust::Noted(&trust, &doubt),
            revoked: self.lists.get(),
            identity: identity.as_ref(),
            oldest,
            suites: secret.as_ref().map_or(&[], |own| &own.suites),
            ccm: true,
            session: way.session.as_ref(),
            watch: way.watch.as_ref(),
            keys: KeyLog::environment(),
            ..Settings::default()
        };
        let settings = match &priority {
            Some(priority) => Settings {
                oldest: priority.oldest,
                newest: priority.newest,
                suites: &priority.suites,
                groups: &priority.groups,
                schemes: &priority.schemes,
                extended: priority.extended,
                outside: priority.outside,
                ..settings
            },
            None => settings,
        };
        let other = tcp.try_clone()?;
        let client = Client::connect(tcp, host, &settings).map_err(|error| {
            match Fault::of(&error) {
                Some(Fault::Untrusted(_)) => {
                    let (path, rest) = (Some(20), Doubts::default());
                    self.warn(opt, host, Doubts { path, ..rest });
                    told(5)
                }
                // What --ciphers demands, in the words of GNU wget.
                Some(Fault::Outside) => refuse("An algorithm that is not enabled was negotiated."),
                Some(Fault::Extended) => {
                    refuse("One of the involved algorithms has insufficient security level.")
                }
                Some(Fault::Alert(code)) => {
                    let name = alert(code);
                    opt.note(format_args!(
                        "GnuTLS: A TLS fatal alert has been received.\n"
                    ));
                    refuse(&format!("received alert [{code}]: {name}"))
                }
                Some(Fault::Version) => {
                    refuse("A packet with illegal or unsupported version was received.")
                }
                Some(Fault::Foreign) => refuse("An unexpected TLS packet was received."),
                _ if error.kind() == io::ErrorKind::UnexpectedEof => {
                    refuse("The TLS connection was non-properly terminated.")
                }
                _ => fail(&reason(&error), 4),
            }
        })?;
        if let Some(known) = way.doubt {
            match client.resumed() {
                true => doubt.set(known.get()),
                false => known.set(doubt.get()),
            }
        }
        self.warn(opt, host, doubt.get());
        let pinned = self.pin.as_ref();
        if pinned.is_some_and(|pin| !known(opt, pin.as_bytes(), &client.public_key())) {
            opt.note(format_args!(
                "The public key does not match pinned public key!\n"
            ));
            return Err(told(5));
        }
        if doubt.get().any() && !self.insecure {
            return Err(told(5));
        }
        client.keep();
        Ok((other, client))
    }
    /// Say all that is wrong with a certificate.
    fn warn(&self, opt: &Options, host: &[u8], doubts: Doubts) {
        let host = bu_quote::locale(OsStr::from_bytes(host));
        let level = if self.insecure { "WARNING" } else { "ERROR" };
        let say = |text| opt.note(format_args!("{level}: The certificate of {host} {text}.\n"));
        if doubts.path.or(doubts.date).is_some() {
            say("is not trusted");
        }
        match doubts.path {
            Some(23) => say("has been revoked"),
            Some(_) => say("doesn't have a known issuer"),
            None => {}
        }
        match doubts.date {
            Some(9) => {
                say("is not yet activated");
                opt.note(format_args!("The certificate has not yet been activated\n"));
            }
            Some(_) => {
                say("has expired");
                opt.note(format_args!("The certificate has expired\n"));
            }
            None => {}
        }
        if doubts.name {
            opt.note(format_args!(
                "The certificate's owner does not match hostname {host}\n"
            ));
        }
    }
}

/// An alert of TLS (RFC 8446 section 6) in the words of GNU wget.
fn alert(code: u8) -> &'static str {
    match code {
        0 => "Close notify",
        10 => "Unexpected message",
        20 => "Bad record MAC",
        21 => "Decryption failed",
        22 => "Record overflow",
        30 => "Decompression failed",
        40 => "Handshake failed",
        41 => "No certificate (SSL 3.0)",
        42 => "Certificate is bad",
        43 => "Certificate is not supported",
        44 => "Certificate was revoked",
        45 => "Certificate is expired",
        46 => "Unknown certificate",
        47 => "Illegal parameter",
        48 => "CA is unknown",
        49 => "Access was denied",
        50 => "Decode error",
        51 => "Decrypt error",
        60 => "Export restriction",
        70 => "Error in protocol version",
        71 => "Insufficient security",
        80 => "Internal error",
        86 => "Inappropriate fallback",
        90 => "User canceled",
        100 => "No renegotiation is allowed",
        109 => "An extension was expected but was not seen",
        110 => "An unsupported extension was sent",
        111 => "Could not retrieve the specified certificate",
        112 => "The server name sent was not recognized",
        115 => "The SRP/PSK username is missing or not known",
        116 => "Certificate is required",
        120 => "No supported application protocol could be negotiated",
        _ => "(unknown)",
    }
}

/// The addresses that were looked up, and the last connection, if it can
/// carry another request.
#[derive(Default)]
pub(super) struct Net {
    names: RefCell<HashMap<Vec<u8>, Vec<SocketAddr>>>,
    /// What --bind-address stands for.
    own: OnceCell<Vec<SocketAddr>>,
    kept: RefCell<Option<Line>>,
}

/// A host as it stands before a port.
pub(super) fn bracketed(host: &[u8]) -> String {
    let host = String::from_utf8_lossy(host);
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.into()
    }
}
fn numeric(host: &[u8]) -> bool {
    host.contains(&b':') || bu_inet::parse_ip(host).is_some()
}
/// The addresses that -4, -6, or --prefer-family leaves, in the order to try.
/// The resolver's order holds within each kind.
fn pick(family: Family, found: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let (four, six): (Vec<_>, Vec<_>) = found.iter().partition(|address| address.is_ipv4());
    match family {
        Family::Any => found,
        Family::V4 => four,
        Family::V6 => six,
        Family::First4 => [four, six].concat(),
        Family::First6 => [six, four].concat(),
    }
}
/// Connect from the first of these addresses that is of the right kind, or
/// from any when there are none.
pub(super) fn connect(
    from: &[SocketAddr],
    to: SocketAddr,
    limit: Option<Duration>,
) -> Result<TcpStream> {
    if from.is_empty() {
        return bu_inet::connect(to, limit);
    }
    let same = from.iter().find(|own| own.is_ipv4() == to.is_ipv4());
    let own = same
        .ok_or_else(|| io::Error::new(Unsupported, "Address family not supported by protocol"))?;
    let socket = socket::create(to, socket::Kind::Stream)?;
    socket::set_local(socket.as_fd(), *own)?;
    socket::set_remote(socket.as_fd(), to, limit)?;
    Ok(socket.into())
}
impl Options {
    /// A limit of zero stands for none.
    pub fn limits(&self) -> (Option<Duration>, Option<Duration>) {
        let some = |time: Duration| Some(time).filter(|time| !time.is_zero());
        (
            self.connect_timeout.and_then(some),
            some(self.read_timeout.unwrap_or(Duration::from_secs(900))),
        )
    }
    /// Look up a name, unless this run has done so.
    fn resolve(&self, host: &[u8], port: u16) -> Result<Vec<SocketAddr>> {
        let known = self.net.names.borrow().get(host).cloned();
        let mut found = match known {
            Some(found) => found,
            None => {
                let shown = String::from_utf8_lossy(host);
                let named = !numeric(host);
                if named {
                    self.say(format_args!("Resolving {shown} ({shown})... "));
                }
                let limit = self.name_timeout.filter(|time| !time.is_zero());
                let found = match limit.filter(|_| named) {
                    None => bu_inet::endpoints_of(host, port, self.family),
                    Some(limit) => {
                        let (send, receive) = mpsc::channel();
                        let (host, family) = (host.to_vec(), self.family);
                        let look = move || bu_inet::endpoints_of(&host, port, family);
                        thread::spawn(move || send.send(look()));
                        let late = |_| Err(io::ErrorKind::TimedOut.into());
                        receive.recv_timeout(limit).unwrap_or_else(late)
                    }
                };
                let failed = |text: &str| {
                    let shown = bu_quote::locale(&*shown);
                    self.say(format_args!("failed: {text}.\n"));
                    self.note(format_args!(
                        "wget: unable to resolve host address {shown}\n"
                    ));
                    if self.retry_host {
                        retry(4)
                    } else {
                        told(4)
                    }
                };
                let found = match found {
                    Ok(found) => pick(self.family, found),
                    Err(e) if passed(&e) => return Err(failed("Connection timed out")),
                    Err(e) => return Err(failed(bu_inet::lookup_reason(&e))),
                };
                if found.is_empty() {
                    return Err(failed("No IPv4/IPv6 addresses for host"));
                }
                if named {
                    let shown = found.iter().take(3).map(|address| address.ip().to_string());
                    let mut shown: Vec<_> = shown.collect();
                    if found.len() > 3 {
                        shown.push("...".into());
                    }
                    self.say(format_args!("{}\n", shown.join(", ")));
                }
                if !self.no_names_kept {
                    let all: Vec<_> = found.iter().map(|a| a.ip().to_string()).collect();
                    self.trace(format_args!("Caching {shown} => {}\n", all.join(" ")));
                    let mut names = self.net.names.borrow_mut();
                    names.insert(host.to_vec(), found.clone());
                }
                found
            }
        };
        for address in &mut found {
            address.set_port(port);
        }
        Ok(found)
    }
    /// The addresses that --bind-address has connections come from. GNU wget goes
    /// on without one that it cannot look up, and then shows the server another
    /// address than the user chose.
    pub fn origin(&self) -> Result<&[SocketAddr]> {
        let (Some(name), None) = (&self.bind, self.net.own.get()) else {
            return Ok(self.net.own.get().map_or(&[], Vec::as_slice));
        };
        let found = bu_inet::endpoints_of(name.as_bytes(), 0, self.family).unwrap_or_default();
        let found = pick(self.family, found);
        if name.is_empty() || found.is_empty() {
            let name = bu_quote::locale(name);
            self.note(format_args!(
                "wget: unable to resolve bind address {name}\n"
            ));
            return Err(told(4));
        }
        Ok(self.net.own.get_or_init(|| found))
    }
    /// Connect to the first address that answers.
    pub fn dial(&self, host: &[u8], port: u16) -> Result<(TcpStream, SocketAddr)> {
        let addresses = self.resolve(host, port)?;
        self.reach(host, &addresses)
    }
    pub fn reach(&self, host: &[u8], addresses: &[SocketAddr]) -> Result<(TcpStream, SocketAddr)> {
        let from = self.origin()?;
        let start = |address: SocketAddr| {
            let port = address.port();
            if numeric(host) {
                let host = bracketed(host);
                self.say(format_args!("Connecting to {host}:{port}... "));
            } else {
                let (host, ip) = (String::from_utf8_lossy(host), address.ip());
                self.say(format_args!(
                    "Connecting to {host} ({host})|{ip}|:{port}... "
                ));
            }
        };
        let (limit, read) = self.limits();
        let mut last = None;
        let mut fail = |e: io::Error| {
            self.note(format_args!("failed: {}.\n", reason(&e)));
            last = Some(e.kind());
        };
        let done = |stream: TcpStream, address| {
            self.say(format_args!("connected.\n"));
            stream.set_read_timeout(read)?;
            stream.set_write_timeout(read)?;
            Ok((stream, address))
        };
        // A silent address does not hold up the next one (RFC 8305 section 5).
        // The row of the log is about the last that began, until it is over.
        let (send, receive) = mpsc::channel();
        let mut waiting: Vec<SocketAddr> = Vec::new();
        let mut open = None;
        let mut rest = addresses.iter().copied().peekable();
        loop {
            if let Some(address) = rest.next() {
                if open.take().is_some() {
                    self.say(format_args!("no answer yet.\n"));
                }
                start(address);
                let alone = waiting.is_empty() && rest.peek().is_none();
                let other = send.clone();
                let own = from.to_vec();
                let attempt = move || other.send((address, connect(&own, address, limit)));
                if alone || thread::Builder::new().spawn(attempt).is_err() {
                    match connect(from, address, limit) {
                        Ok(stream) => return done(stream, address),
                        Err(e) => fail(e),
                    }
                } else {
                    waiting.push(address);
                    open = Some(address);
                }
            }
            // Until the next one begins, or all of them are over.
            while !waiting.is_empty() {
                let answer = match rest.peek() {
                    Some(_) => receive.recv_timeout(bu_inet::HEAD_START).ok(),
                    None => receive.recv().ok(),
                };
                let Some((address, result)) = answer else {
                    break;
                };
                waiting.retain(|other| *other != address);
                if open != Some(address) {
                    if open.take().is_some() {
                        self.say(format_args!("no answer yet.\n"));
                    }
                    start(address);
                }
                open = None;
                match result {
                    Ok(stream) => return done(stream, address),
                    Err(e) => fail(e),
                }
                if rest.peek().is_some() {
                    break;
                }
            }
            if waiting.is_empty() && rest.peek().is_none() {
                break;
            }
        }
        let stuck = matches!(
            last,
            Some(ConnectionRefused | NetworkUnreachable | HostUnreachable | Unsupported)
        );
        Err(if stuck && !self.retry_refused {
            told(4)
        } else {
            retry(4)
        })
    }

    /// Whether each connection carries one request.
    pub fn once(&self) -> bool {
        self.single_use || self.ignore_length
    }
    /// The proxy for a URL, if there is one to use.
    pub fn proxy(&self, url: &Url) -> Result<Option<Url>> {
        let (index, name) = match url.scheme {
            Scheme::Http => (0, "http_proxy"),
            Scheme::Https => (1, "https_proxy"),
            Scheme::Ftp => (2, "ftp_proxy"),
            // No setting names this one, as in GNU wget.
            Scheme::Ftps => (3, "ftps_proxy"),
        };
        let names = match &self.no_proxy {
            Some(names) => names.clone(),
            None => {
                let text = std::env::var_os("no_proxy").unwrap_or_default();
                let names = text
                    .as_bytes()
                    .split(|b| *b == b',')
                    .map(<[u8]>::trim_ascii);
                names
                    .filter(|name| !name.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect()
            }
        };
        let near = |name: &Vec<u8>| {
            let name = name.to_ascii_lowercase();
            let rest = url.host.strip_suffix(&name[..]);
            rest.is_some_and(|rest| {
                rest.is_empty() || rest.ends_with(b".") || name.starts_with(b".")
            })
        };
        if self.direct || names.iter().any(near) {
            return Ok(None);
        }
        let given = self.proxies.get(index).cloned().flatten();
        let given = given.or_else(|| std::env::var_os(name));
        let Some(text) = given.filter(|text| !text.is_empty()) else {
            return Ok(None);
        };
        let text = text.as_bytes();
        let parsed =
            web::address(text, self).map_err(|text| format!("Error parsing proxy URL {text}"));
        let parsed = parsed.and_then(|proxy| match proxy.scheme {
            Scheme::Http => Ok(proxy),
            _ => Err(format!("Error in proxy URL {}: Must be HTTP", masked(text))),
        });
        parsed.map(Some).map_err(|error| {
            self.note(format_args!("{error}.\n"));
            told(8)
        })
    }
}

/// A connection to a server that can carry one request after another.
pub(super) struct Line {
    host: Vec<u8>,
    port: u16,
    secure: bool,
    /// None for a tunnel through a proxy.
    address: Option<SocketAddr>,
    /// Who logged the connection in with NTLM, and at which server.
    owner: Option<(Login, Vec<u8>, u16)>,
    input: BufReader<Box<dyn Stream>>,
    tcp: TcpStream,
}
/// Who sends a request, and what it does with its connection.
pub(super) struct User<'a> {
    /// The login for the server.
    pub login: Option<&'a Login>,
    /// The request is one of those that log the connection in.
    pub joins: bool,
    /// Another request has to follow on the same connection.
    pub stays: bool,
}
impl Line {
    /// Whether requests of this user can go to this server here. A connection
    /// that is logged in serves no one else, and not another server behind the
    /// same proxy.
    fn serves(&self, url: &Url, user: &User) -> bool {
        self.owner.as_ref().is_none_or(|(login, host, port)| {
            user.login == Some(login) && *host == url.host && *port == url.port
        })
    }
    /// Whether the connection can take another request, as far as this side
    /// can tell.
    fn fit(&mut self) -> bool {
        let quiet = self.tcp.set_nonblocking(true).is_ok() && self.input.get_mut().quiet();
        self.tcp.set_nonblocking(false).is_ok() && quiet
    }
    /// The connection for a URL: the last one, or a new one.
    fn open(url: &Url, proxy: Option<&Url>, opt: &Options, user: &User) -> Result<Self> {
        let secure = url.scheme == Scheme::Https;
        let tunnel = secure && proxy.is_some();
        let near = proxy.unwrap_or(url);
        // What a kept connection has to lead to.
        let end = if tunnel { url } else { near };
        let kept = opt.net.kept.take();
        let mut kept = kept.filter(|line| {
            line.port == end.port && line.secure == secure && line.serves(url, user)
        });
        if kept
            .as_mut()
            .is_some_and(|line| line.host != end.host || !line.fit())
        {
            let other = kept.take().filter(|_| !secure);
            // Another name can stand for the same server.
            if let Some(mut line) = other.filter(|line| line.host != end.host) {
                let addresses = opt.resolve(&end.host, end.port)?;
                if line.address.is_some_and(|a| addresses.contains(&a)) && line.fit() {
                    kept = Some(line);
                }
            }
        }
        if let Some(line) = kept {
            let host = bracketed(&line.host);
            opt.say(format_args!(
                "Reusing existing connection to {host}:{}.\n",
                line.port
            ));
            return Ok(line);
        }
        if secure {
            opt.security.ready(opt)?;
        }
        let (mut tcp, address) = opt.dial(&near.host, near.port)?;
        if let Some(proxy) = proxy.filter(|_| tunnel) {
            pass(&mut tcp, url, proxy, opt)?;
        }
        let line = |stream, tcp| Self {
            host: end.host.clone(),
            port: end.port,
            secure,
            address: (!tunnel).then_some(address),
            owner: None,
            input: BufReader::new(stream),
            tcp,
        };
        if !secure {
            let other = tcp.try_clone()?;
            return Ok(line(Box::new(tcp) as Box<dyn Stream>, other));
        }
        let (other, client) = opt.security.wrap(opt, tcp, &url.host, Way::default())?;
        Ok(line(Box::new(client), other))
    }
}
/// Ask a proxy for a tunnel.
fn pass(tcp: &mut TcpStream, url: &Url, proxy: &Url, opt: &Options) -> Result<()> {
    let place = format!("{}:{}", bracketed(&url.host), url.port);
    let mut text = format!("CONNECT {place} HTTP/1.1\r\n").into_bytes();
    if let Some(agent) = web::agent(opt) {
        text.extend([b"User-Agent: ", &agent[..], b"\r\n"].concat());
    }
    if let Some(login) = web::proxy_login(proxy, opt) {
        text.extend([b"Proxy-Authorization: ", &login[..], b"\r\n"].concat());
    }
    text.extend(format!("Host: {place}\r\n\r\n").bytes());
    tcp.write_all(&text)?;
    // Nothing follows the header until this side speaks, so reading more than
    // the header takes nothing from TLS.
    let mut input = BufReader::new(&*tcp);
    let reply = Response::read_raw(&mut input, true, &mut Vec::new());
    let text = match reply {
        Ok(reply) if reply.status == 200 => return Ok(()),
        Ok(reply) => String::from_utf8_lossy(&reply.reason).into_owned(),
        Err(e) => reason(&e),
    };
    opt.note(format_args!("Proxy tunneling failed: {text}"));
    opt.note(format_args!("Unable to establish SSL connection.\n"));
    opt.say(format_args!("\n"));
    Err(told(4))
}

/// The body of a reply, on the connection that brings it.
pub(super) struct Body<'a> {
    line: Line,
    opt: &'a Options,
    lasts: bool,
    /// What --warc-file is to get.
    tape: Option<Tape>,
}
impl Read for Body<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let n = self.line.input.read(buf)?;
        if let Some(tape) = &mut self.tape {
            tape.add(&buf[..n]);
        }
        Ok(n)
    }
}
impl BufRead for Body<'_> {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        self.line.input.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        if let Some(tape) = &mut self.tape {
            tape.add(&self.line.input.buffer()[..n]);
        }
        self.line.input.consume(n)
    }
}
impl Body<'_> {
    /// Give the archive what came. `broken` says that the rest makes no sense.
    pub fn record(&mut self, broken: bool) {
        let Some(mut tape) = self.tape.take() else {
            return;
        };
        if broken {
            tape.add(self.line.input.buffer());
        }
        if let Some(archive) = &self.opt.archive {
            archive.response(self.opt, tape);
        }
    }
    /// Read a body that only the archive wants.
    fn archive(mut self, reply: Response) {
        let whole = reply.length();
        let mut meter = Meter::new(self.opt, &Name(OsString::new()), 0, whole);
        let result = web::copy(&mut reply.body(&mut self), &mut io::sink(), &mut meter);
        meter.finish();
        self.record(result.is_err());
        if result.is_ok() {
            self.keep()
        }
    }
    /// Leave the connection to the next request. The body was read to its end.
    pub fn keep(self) {
        if self.lasts && self.line.input.buffer().is_empty() {
            *self.opt.net.kept.borrow_mut() = Some(self.line);
        }
    }
    /// Read a body that no one wants for the sake of the connection, unless
    /// it is long.
    pub fn skip(self, reply: Response) {
        self.pass(reply, false)
    }
    /// The same. `stays` says that the next request has to go over the same
    /// connection, so that a long body is read too.
    pub fn pass(mut self, reply: Response, stays: bool) {
        const SPARE: u64 = 64 * 1024;
        if reply.status == 204 {
            self.tape = None;
        }
        if self.tape.is_some() {
            return self.archive(reply);
        }
        let size = reply.length();
        if !self.lasts || size.is_some_and(|n| n > SPARE) && !stays {
            return;
        }
        let mut rest = reply.body(&mut self);
        let mut text = Vec::new();
        let start = (&mut rest).take(SPARE + 1).read_to_end(&mut text);
        let long = text.len() as u64 > SPARE;
        let whole = match long {
            true => stays && io::copy(&mut rest, &mut io::sink()).is_ok(),
            false => start.is_ok(),
        };
        if whole {
            if let Some(size) = size.filter(|size| *size > 0 && !long) {
                let text = String::from_utf8_lossy(&text);
                self.opt.trace(format_args!(
                    "Skipping {size} bytes of body: [{text}] done.\n"
                ));
            }
            self.keep()
        }
    }
}

/// A reply with its header as it arrived, that of the last one if the server
/// sent others before.
pub(super) struct Reply {
    pub head: Response,
    pub raw: Vec<u8>,
}

/// The header of a request as the log has it. The URL of FTP that a proxy gets has
/// the password in it, and a login with Basic is one that anyone can read.
fn secretless(head: &[u8], url: &Url) -> String {
    let mut out = String::new();
    for (index, row) in head.split_inclusive(|b| *b == b'\n').enumerate() {
        let (name, value) = split(row, b':');
        let named = |own: &&[u8]| name.eq_ignore_ascii_case(own);
        let login = [&b"Authorization"[..], b"Proxy-Authorization"]
            .iter()
            .any(named);
        let basic = value.trim_ascii_start().get(..6);
        if index == 0 && url.scheme.is_ftp() {
            out += &masked(row);
        } else if login && basic.is_some_and(|basic| basic.eq_ignore_ascii_case(b"Basic ")) {
            out += &format!("{}: Basic *password*\r\n", String::from_utf8_lossy(name));
        } else {
            out += &String::from_utf8_lossy(row);
        }
    }
    out
}

/// Send a request, over the connection of the last one if it leads to the
/// same server, and read the header of the reply. `alone` says that the reply
/// has no body.
pub(super) fn send<'a>(
    url: &Url,
    proxy: Option<&Url>,
    opt: &'a Options,
    user: &User,
    alone: bool,
    request: &Request,
    body: Option<&[u8]>,
) -> Result<(Reply, Body<'a>)> {
    let mut line = Line::open(url, proxy, opt, user)?;
    if let Some(login) = user.login.filter(|_| user.joins) {
        line.owner = Some((login.clone(), url.host.clone(), url.port));
    }
    if opt.debug {
        let mut text = Vec::new();
        request.send(&mut text, body)?;
        let size = body.map_or(0, <[u8]>::len);
        let text = secretless(&text[..text.len() - size], url);
        opt.trace(format_args!(
            "\n---request begin---\n{text}---request end---\n"
        ));
        if let Some(body) = body.filter(|body| !body.is_empty()) {
            let body = String::from_utf8_lossy(body);
            opt.trace(format_args!("[BODY data: {body}]\n"));
        }
    }
    let sent = request.send(line.input.get_mut(), body);
    if let Err(e) = sent {
        opt.note(format_args!(
            "Failed writing HTTP request: {}.\n",
            reason(&e)
        ));
        return Err(retry(4));
    }
    let what = if proxy.is_some() { "Proxy" } else { "HTTP" };
    opt.say(format_args!("{what} request sent, awaiting response... "));
    let peer = line.tcp.peer_addr().ok().filter(|_| proxy.is_none());
    let peer = peer.map(|peer| peer.ip());
    let mut place = url.clone();
    place.login = None;
    let place = show(&place);
    let mut written = None;
    if let Some(archive) = &opt.archive {
        let mut text = Vec::new();
        request.send(&mut text, body)?;
        written = archive.request(opt, &place, peer, &text, body);
    }
    let start = match line.input.fill_buf() {
        Ok([]) => {
            opt.note(format_args!("No data received.\n"));
            return Err(retry(4));
        }
        // In TLS 1.3 a server can refuse a certificate this late.
        Err(e) => {
            opt.note(format_args!("Read error ({}) in headers.\n", reason(&e)));
            return Err(retry(4));
        }
        Ok(start) => start,
    };
    let mut raw = Vec::new();
    let form = start.len().min(4);
    let bare = start[..form] != b"HTTP"[..form];
    let reply = if bare {
        // HTTP/0.9 has no header.
        let head = b"HTTP/1.0 200 No headers, assuming HTTP/0.9\r\n\r\n";
        Response::read_raw(&mut &head[..], false, &mut Vec::new())
    } else {
        Response::read_raw(&mut line.input, alone, &mut raw)
    };
    if !raw.is_empty() {
        let text = String::from_utf8_lossy(&raw);
        opt.trace(format_args!(
            "\n---response begin---\n{text}---response end---\n"
        ));
    }
    // A server can send others before the last header, which only -d and an archive show.
    let end = raw.len().saturating_sub(4);
    let last = raw[..end].windows(4).rposition(|row| row == b"\r\n\r\n");
    let last = last.map_or(0, |at| at + 4);
    if opt.show && !raw.is_empty() {
        let text = String::from_utf8_lossy(&raw[last..]);
        let rows = text.split("\r\n").filter(|row| !row.is_empty());
        let rows: String = rows.map(|row| format!("  {row}\n")).collect();
        opt.say(format_args!("\n"));
        opt.always(format_args!("{rows}"));
    }
    let mut reply = match reply {
        Ok(reply) => reply,
        Err(e) if e.kind() == InvalidData && !raw.is_empty() => {
            // Another try would bring the same.
            opt.note(format_args!("Malformed header.\n"));
            return Err(told(7));
        }
        Err(e) if e.kind() == InvalidData => {
            opt.say(format_args!("-1\n"));
            opt.note(format_args!(
                "{} ERROR -1: Malformed status line.\n",
                clock()
            ));
            return Err(retry(4));
        }
        Err(e) => {
            opt.note(format_args!("Read error ({}) in headers.\n", reason(&e)));
            return Err(retry(4));
        }
    };
    if opt.ignore_length && !alone && !user.stays {
        reply.ignore_length();
    }
    if !opt.show || raw.is_empty() {
        let text = String::from_utf8_lossy(&reply.reason);
        opt.say(format_args!("{} {text}\n", reply.status));
    }
    let raw = raw.split_off(last);
    let lasts = reply.lasts() && (user.stays || !opt.once());
    let mut tape = None;
    if let (Some(archive), Some(request)) = (&opt.archive, written) {
        let mut all = opt.warc.digest();
        if let Some(all) = &mut all {
            all.update(&raw);
        }
        let media = web::media(&reply).filter(|media| !media.is_empty());
        tape = archive.spool(opt).map(|data| Tape {
            url: place,
            request,
            peer,
            head: raw.clone(),
            status: reply.status,
            media: media.map(|media| String::from_utf8_lossy(media).into_owned()),
            place: reply.header(b"Location").map(<[u8]>::to_vec),
            data,
            all,
        });
    }
    let body = Body {
        line,
        opt,
        lasts,
        tape,
    };
    Ok((Reply { head: reply, raw }, body))
}

#[test]
fn a_request_in_the_log_has_no_password() {
    let login = "Authorization: Basic dTpw\r\nProxy-Authorization: basic dTpw\r\n";
    let head = format!("GET ftp://u:p%40w@h:2121/a?b HTTP/1.1\r\nHost: h:2121\r\n{login}\r\n");
    let ftp = Url::parse(b"ftp://u:p%40w@h:2121/a").unwrap();
    assert_eq!(
        secretless(head.as_bytes(), &ftp),
        "GET ftp://u:*password*@h:2121/a?b HTTP/1.1\r\nHost: h:2121\r\n\
         Authorization: Basic *password*\r\nProxy-Authorization: Basic *password*\r\n\r\n"
    );
    // Nothing else changes, and a target is not taken for a login.
    let head = "GET /?u=http://a:b@c/ HTTP/1.1\r\nAuthorization: Digest a=\"b\"\r\n\r\n";
    let http = Url::parse(b"http://h/").unwrap();
    assert_eq!(secretless(head.as_bytes(), &http), head);
}
