//! TLS over a connection: what the options ask of it, for the server and for
//! an HTTPS proxy, each of which has options of its own.
use super::*;
use crate::connect::{Stream, Wire};
use crate::options::Given;
use crate::trace;
use crate::transfer::{held, transport, TIME};
use bu_tls::{Authorities, Client, Fault, Identity, IdentityError, Session, Trust, Version, Watch};
use std::sync::{Arc, Mutex};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, rc::Rc};

/// Whose options count.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Side {
    Server,
    Proxy,
}
/// The options about a server that an HTTPS proxy has too. It keeps to none of
/// the others, such as --tls-max and --curves.
const PAIRS: [(&str, &str); 10] = [
    ("cacert", "proxy-cacert"),
    ("capath", "proxy-capath"),
    ("cert", "proxy-cert"),
    ("cert-type", "proxy-cert-type"),
    ("ciphers", "proxy-ciphers"),
    ("insecure", "proxy-insecure"),
    ("key", "proxy-key"),
    ("key-type", "proxy-key-type"),
    ("pinnedpubkey", "proxy-pinnedpubkey"),
    ("tls13-ciphers", "proxy-tls13-ciphers"),
];
impl Side {
    fn name(self, name: &'static str) -> Option<&'static str> {
        match self {
            Self::Server => Some(name),
            Self::Proxy => {
                let pair = PAIRS.iter().find(|(own, _)| *own == name);
                pair.map(|(_, proxy)| *proxy)
            }
        }
    }
    fn get<'a>(self, opts: &'a Options, name: &'static str) -> Option<&'a [u8]> {
        opts.get(self.name(name)?)
    }
    pub(crate) fn has(self, opts: &Options, name: &'static str) -> bool {
        self.name(name).is_some_and(|name| opts.has(name))
    }
}

/// The versions of TLS between --tlsv1.x and --tls-max. This curl has none
/// before 1.2, so an older minimum stands for that one.
fn versions(opts: &Options, side: Side) -> Result<(Version, Version)> {
    if side == Side::Proxy {
        return Ok((Version::Tls12, Version::Tls13));
    }
    let minimums = ["tlsv1", "tlsv1.0", "tlsv1.1", "tlsv1.2", "tlsv1.3"];
    let oldest = match opts.last(&minimums) {
        Some("tlsv1.3") => Version::Tls13,
        _ => Version::Tls12,
    };
    let newest = match opts.get("tls-max") {
        None | Some(b"default" | b"1.3") => Version::Tls13,
        Some(b"1.2") => Version::Tls12,
        Some(b"1.0" | b"1.1") => return Err((35, "TLS before 1.2 is unsupported")),
        Some(_) => return Err((2, "option --tls-max: is badly used here")),
    };
    if newest < oldest {
        return Err((35, "--tls-max is older than the least version of TLS"));
    }
    Ok((oldest, newest))
}

/// The file and the password of --cert, where "\:" is a colon of the name.
fn certificate(value: &[u8]) -> Vec<u8> {
    let mut name = Vec::new();
    let mut rest = value.iter().copied().peekable();
    while let Some(byte) = rest.next() {
        match byte {
            b':' => break,
            b'\\' if matches!(rest.peek(), Some(b':' | b'\\')) => name.extend(rest.next()),
            _ => name.push(byte),
        }
    }
    name
}
/// The certificate of --cert and the key of --key, which can share a file.
fn identity(opts: &Options, side: Side) -> Result<Option<Identity>> {
    let Some(value) = side.get(opts, "cert") else {
        return Ok(None);
    };
    let name = certificate(value);
    let key = side.get(opts, "key").unwrap_or(&name);
    // The files tell what they are, so the types only have to agree.
    let unread = |name: &[u8], own: bool| {
        let shown = String::from_utf8_lossy(name);
        let kind = side.get(opts, if own { "cert-type" } else { "key-type" });
        let kind = String::from_utf8_lossy(kind.unwrap_or(b"PEM"));
        let text = if own {
            format!("could not load {kind} client certificate from {shown}")
        } else {
            format!("unable to set private key file: '{shown}' type {kind}")
        };
        message(58, text)
    };
    let read = |name: &[u8], own: bool| {
        let kind = side.get(opts, if own { "cert-type" } else { "key-type" });
        let kind = kind.unwrap_or(b"PEM");
        let der = match &kind.to_ascii_uppercase()[..] {
            b"PEM" => false,
            b"DER" => true,
            _ if own => {
                let kind = String::from_utf8_lossy(kind);
                let text = format!("not supported file type '{kind}' for certificate");
                return Err(message(58, text));
            }
            _ => return Err((58, "not supported file type for private key")),
        };
        let data = std::fs::read(OsStr::from_bytes(name)).ok();
        let data = data.filter(|data| (data.first() == Some(&48)) == der);
        data.ok_or_else(|| unread(name, own))
    };
    let chain = read(&name, true)?;
    let secret = read(key, false)?;
    Identity::read(&chain, &secret)
        .map(Some)
        .map_err(|error| match error {
            IdentityError::Certificate => unread(&name, true),
            IdentityError::Key => unread(key, false),
            IdentityError::Encrypted => {
                let (code, text) = unread(key, false);
                message(code, format!("{text}, which has a password"))
            }
            IdentityError::Mismatch => {
                (58, "Private key does not match the certificate public key")
            }
        })
}

/// The authorities that --cacert and --capath name, or else, for a server,
/// those of the variables that curl(1) lists. None leaves it to the system.
fn authorities(opts: &Options, side: Side) -> Result<Option<Authorities>> {
    let wrong = |name: &[u8]| {
        let name = String::from_utf8_lossy(name);
        message(77, format!("error setting certificate file: {name}"))
    };
    let set = |name: &str| {
        let value = std::env::var_os(name)?.as_bytes().to_vec();
        Some(value).filter(|value| !value.is_empty())
    };
    let own = |name| side.get(opts, name).map(<[u8]>::to_vec);
    let (mut file, mut directory) = (own("cacert"), own("capath"));
    let named = directory.is_some();
    if file.is_none() && directory.is_none() && side == Side::Server {
        file = set("CURL_CA_BUNDLE");
        if file.is_none() {
            file = set("SSL_CERT_FILE");
            directory = set("SSL_CERT_DIR");
        }
    }
    let mut roots: Option<Authorities> = None;
    if let Some(name) = file {
        let text = std::fs::read(OsStr::from_bytes(&name)).ok();
        let found = text.and_then(|text| Authorities::read(&text));
        roots = Some(found.ok_or_else(|| wrong(&name))?);
    }
    if let Some(name) = directory {
        match Authorities::directory(std::path::Path::new(OsStr::from_bytes(&name))) {
            Some(found) => match &mut roots {
                Some(roots) => roots.join(found),
                None => roots = Some(found),
            },
            // The variable for a directory is one more place to look.
            None if roots.is_some() && !named => {}
            None => return Err(wrong(&name)),
        }
    }
    Ok(roots)
}

/// Who is at the other end of TLS.
pub(crate) struct Peer<'a> {
    pub(crate) side: Side,
    /// Whether the connection has TLS of its own, to a proxy.
    pub(crate) inner: bool,
    /// Whether it is the server or the proxy of the user, and not a server that
    /// a redirect names. It alone sees the certificate of --cert.
    pub(crate) own: bool,
    pub(crate) server: (&'a [u8], u16),
    pub(crate) protocols: &'a [&'a [u8]],
    pub(crate) sessions: &'a Arc<Sessions>,
    /// The one connection that its sessions belong to. An FTP server wants to
    /// see that of the commands on the connections for data.
    pub(crate) only: Option<u64>,
}

/// The sessions that servers let this curl take up again, the newest first.
#[derive(Default)]
pub(crate) struct Sessions(Mutex<Vec<(Key, Session)>>);
/// What a session belongs to. A certificate that one set of options accepts
/// says nothing about another set.
#[derive(Clone, PartialEq)]
struct Key {
    proxy: bool,
    own: bool,
    host: Vec<u8>,
    port: u16,
    only: Option<u64>,
    options: Vec<Given>,
}
impl Key {
    fn new(opts: &Options, peer: &Peer) -> Self {
        const OWN: [&str; 9] = [
            "cert-status",
            "curves",
            "pass",
            "proxy-pass",
            "sigalgs",
            "tls-max",
            "tlsv1",
            "tlsv1.2",
            "tlsv1.3",
        ];
        let pairs = PAIRS.iter().flat_map(|(own, proxy)| [*own, *proxy]);
        let names: Vec<&str> = pairs.chain(OWN).collect();
        Self {
            proxy: peer.side == Side::Proxy,
            own: peer.own,
            host: peer.server.0.to_vec(),
            port: peer.server.1,
            only: peer.only,
            options: opts.uses(&names).collect(),
        }
    }
}
impl Sessions {
    /// A ticket of TLS 1.3 counts once, so that no one can tell from it that two
    /// connections have the same client (RFC 8446 appendix C.4).
    fn take(&self, key: &Key) -> Option<Session> {
        let mut list = held(&self.0);
        list.retain(|(_, session)| session.fresh());
        let at = list.iter().position(|(own, _)| own == key)?;
        match list[at].1.version() {
            Version::Tls13 => Some(list.remove(at).1),
            Version::Tls12 => Some(list[at].1.clone()),
        }
    }
    fn keep(&self, key: &Key, session: Session) {
        const MOST: usize = 25;
        let mut list = held(&self.0);
        if session.version() == Version::Tls12 {
            list.retain(|(own, _)| own != key);
        }
        list.insert(0, (key.clone(), session));
        list.truncate(MOST);
    }
}
/// Puts the sessions of a connection where the next one finds them.
struct Keeper(Arc<Sessions>, Key);
impl Watch for Keeper {
    fn session(&self, session: Session) {
        self.0.keep(&self.1, session);
    }
}
/// The session to take up again with this server, if there is one.
pub(crate) fn recall(opts: &Options, peer: &Peer) -> Option<Box<Session>> {
    if opts.lacks("sessionid") {
        return None;
    }
    let session = peer.sessions.take(&Key::new(opts, peer))?;
    // The reference keeps no protocol for a session of TLS 1.2.
    let name = session
        .protocol()
        .filter(|_| session.version() == Version::Tls13);
    let name = String::from_utf8_lossy(name.unwrap_or(b"-"));
    trace::info(&format!("SSL reusing session with ALPN '{name}'"));
    Some(Box::new(session))
}

/// TLS over a connection, trusting the system's authorities, those that the
/// user names, or with -k anyone.
pub(crate) fn secure(opts: &Options, peer: &Peer, wire: Wire) -> Result<Client<Wire>> {
    resume(opts, peer, recall(opts, peer), wire)
}
/// TLS that takes up a session, if there is one.
pub(crate) fn resume(
    opts: &Options,
    peer: &Peer,
    session: Option<Box<Session>>,
    wire: Wire,
) -> Result<Client<Wire>> {
    let side = peer.side;
    let anyone = side.has(opts, "insecure");
    let roots = if anyone {
        None
    } else {
        authorities(opts, side)?
    };
    let identity = if peer.own {
        identity(opts, side)?
    } else {
        None
    };
    let (oldest, newest) = versions(opts, side)?;
    let limits = Limits::read(opts, side)?;
    let keeper = Keeper(peer.sessions.clone(), Key::new(opts, peer));
    let keeper: Rc<dyn Watch> = Rc::new(keeper);
    let settings = bu_tls::Settings {
        trust: match &roots {
            _ if anyone => Trust::Anyone,
            Some(roots) => Trust::Only(roots),
            None => Trust::System,
        },
        protocols: peer.protocols,
        identity: identity.as_ref(),
        oldest,
        newest,
        suites: &limits.suites,
        groups: &limits.groups,
        schemes: &limits.schemes,
        session: session.as_deref(),
        early: None,
        watch: Some(&keeper).filter(|_| !opts.lacks("sessionid")),
    };
    if !settings.protocols.is_empty() {
        let offered = settings.protocols.join(&b","[..]);
        let offered = String::from_utf8_lossy(&offered);
        trace::info(&format!("ALPN: curl offers {offered}"));
    }
    let client = Client::connect(wire, peer.server.0, &settings);
    let client = client.inspect(|client| {
        let version = match client.version() {
            Version::Tls12 => "TLSv1.2",
            Version::Tls13 => "TLSv1.3",
        };
        trace::info(&format!("SSL connection using {version}"));
        match client.protocol() {
            Some(name) => {
                let name = String::from_utf8_lossy(name);
                trace::info(&format!("ALPN: server accepted {name}"));
            }
            None if settings.protocols.is_empty() => {}
            None => trace::info("ALPN: server did not agree on a protocol. Uses default."),
        }
        trace::info(match settings.trust {
            Trust::Anyone => "SSL certificate verification failed, continuing anyway.",
            _ => "SSL certificate verified.",
        });
    });
    let client = client.map_err(|e| match Fault::of(&e) {
        // The reference loses the reason when its own alert went out through
        // TLS to a proxy, and ends with the status of a failed handshake.
        Some(Fault::Untrusted(reason)) if peer.inner => {
            trace::info(&format!("SSL certificate problem: {reason}"));
            (35, "TLS connect error: error:00000000:lib(0)::reason(0)")
        }
        Some(Fault::Untrusted(reason)) => message(60, format!("SSL certificate problem: {reason}")),
        _ if e.kind() == io::ErrorKind::InvalidData => {
            message(35, format!("TLS connect error: {e}"))
        }
        _ if e.kind() == io::ErrorKind::NotFound => {
            message(77, format!("error setting certificate file: {e}"))
        }
        _ if transport(e) == TIME => TIME,
        _ => (35, "TLS connect error: the connection ended"),
    })?;
    // This client never asks for the status of a certificate, so no server
    // sends one.
    if side.has(opts, "cert-status") {
        return Err((91, "No OCSP response received"));
    }
    let pin = side.get(opts, "pinnedpubkey");
    if pin.is_some_and(|pin| !bu_tls::pin::matches(pin, &client.public_key())) {
        return Err((90, "SSL: public key does not match pinned public key"));
    }
    Ok(client)
}
impl Stream for Client<Wire> {
    fn quiet(&mut self) -> bool {
        Client::quiet(self)
    }
}

/// What the user leaves of the suites, the groups, and the signatures.
#[derive(Default)]
struct Limits {
    suites: Vec<u16>,
    groups: Vec<u16>,
    schemes: Vec<u16>,
}
impl Limits {
    fn read(opts: &Options, side: Side) -> Result<Self> {
        use bu_tls::names;
        let bad = |what: &str, list: &[u8]| {
            let list = String::from_utf8_lossy(list);
            message(59, format!("failed setting {what}: {list}"))
        };
        let quoted = |what: &str, list: &[u8]| {
            let list = String::from_utf8_lossy(list);
            message(59, format!("failed setting {what}: '{list}'"))
        };
        let given = |name| side.get(opts, name).filter(|list: &&[u8]| !list.is_empty());
        let mut limits = Self::default();
        let (older, modern) = (given("ciphers"), given("tls13-ciphers"));
        if older.is_some() || modern.is_some() {
            // The list for one version leaves the suites of the other.
            for (list, version) in [(older, Version::Tls12), (modern, Version::Tls13)] {
                let own = names::SUITES.iter().filter(|(_, v, _)| *v == version);
                limits.suites.extend(match (list, version) {
                    (None, _) => own.map(|(_, _, id)| *id).collect(),
                    (Some(list), Version::Tls12) => {
                        names::older_suites(list).ok_or_else(|| bad("cipher list", list))?
                    }
                    (Some(list), Version::Tls13) => names::modern_suites(list)
                        .ok_or_else(|| bad("TLS 1.3 cipher suite", list))?,
                });
            }
        }
        if let Some(list) = given("curves") {
            let groups = names::codes(&names::GROUPS, list);
            limits.groups = groups.ok_or_else(|| quoted("curves list", list))?;
        }
        if let Some(list) = given("sigalgs") {
            let schemes = names::codes(&names::SCHEMES, list);
            limits.schemes = schemes.ok_or_else(|| quoted("signature algorithms", list))?;
        }
        Ok(limits)
    }
}

#[test]
fn a_colon_ends_the_name_of_a_certificate() {
    for (value, name) in [
        ("a.pem", "a.pem"),
        ("a.pem:pass:word", "a.pem"),
        (r"C\:\\a.pem:x", r"C:\a.pem"),
        (r"a\b", r"a\b"),
    ] {
        assert_eq!(certificate(value.as_bytes()), name.as_bytes());
    }
}
#[test]
fn a_proxy_has_options_of_its_own() {
    let opts = crate::options::sample(&["-k", "--ciphers", "x", "--proxy-cacert", "a"]);
    assert!(Side::Server.has(&opts, "insecure") && !Side::Proxy.has(&opts, "insecure"));
    assert_eq!(Side::Proxy.get(&opts, "ciphers"), None);
    assert_eq!(Side::Proxy.get(&opts, "cacert"), Some(&b"a"[..]));
    assert_eq!(Side::Proxy.get(&opts, "tls-max"), None);
    for (own, proxy) in PAIRS {
        assert!(crate::table::long(own).is_some() && crate::table::long(proxy).is_some());
    }
}
