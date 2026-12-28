//! TLS over a connection: what the options ask of it, for the server and for
//! an HTTPS proxy, each of which has options of its own.
use super::*;
use crate::connect::{Stream, Wire};
use crate::options::Given;
use crate::report::Report;
use crate::trace;
use crate::transfer::{held, transport, TIME};
use bu_tls::{
    Authorities, Client, Fault, Grounds, Identity, IdentityError, Met, Naming, Piece, Reason,
    Revocations, Session, Sheet, Shut, Status, Trust, Version, Watch,
};
use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

/// Whose options count.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Side {
    Server,
    Proxy,
}
/// The options about a server that an HTTPS proxy has too. It keeps to none of
/// the others, such as --tls-max and --curves.
const PAIRS: [(&str, &str); 15] = [
    ("cacert", "proxy-cacert"),
    ("capath", "proxy-capath"),
    ("cert", "proxy-cert"),
    ("cert-type", "proxy-cert-type"),
    ("ciphers", "proxy-ciphers"),
    ("crlfile", "proxy-crlfile"),
    ("insecure", "proxy-insecure"),
    ("key", "proxy-key"),
    ("key-type", "proxy-key-type"),
    ("pass", "proxy-pass"),
    ("pinnedpubkey", "proxy-pinnedpubkey"),
    ("tls13-ciphers", "proxy-tls13-ciphers"),
    ("tlsauthtype", "proxy-tlsauthtype"),
    ("tlspassword", "proxy-tlspassword"),
    ("tlsuser", "proxy-tlsuser"),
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
        // These two count for a proxy as well, unless it has its own.
        let shared = matches!(name, "capath" | "crlfile");
        let own = opts.get(self.name(name)?);
        own.or_else(|| opts.get(name).filter(|_| shared))
    }
    pub(crate) fn has(self, opts: &Options, name: &'static str) -> bool {
        self.name(name).is_some_and(|name| opts.has(name))
    }
}

/// The versions of TLS that the options name: the oldest one, if any do, and the
/// newest one.
fn versions(opts: &Options, side: Side) -> Result<(Option<Version>, Version)> {
    if side == Side::Proxy {
        let least = opts.has("proxy-tlsv1").then_some(Version::Tls10);
        return Ok((least, Version::Tls13));
    }
    let minimums = ["tlsv1", "tlsv1.0", "tlsv1.1", "tlsv1.2", "tlsv1.3"];
    let least = match opts.last(&minimums) {
        Some("tlsv1.3") => Some(Version::Tls13),
        Some("tlsv1.2") => Some(Version::Tls12),
        Some("tlsv1.1") => Some(Version::Tls11),
        Some(_) => Some(Version::Tls10),
        None => None,
    };
    let most = match opts.get("tls-max") {
        None | Some(b"default" | b"1.3") => Version::Tls13,
        Some(b"1.2") => Version::Tls12,
        Some(b"1.1") => Version::Tls11,
        Some(b"1.0") => Version::Tls10,
        Some(_) => return Err((2, "option --tls-max: is badly used here")),
    };
    if least.is_some_and(|least| most < least) {
        return Err((35, "CURL_SSLVERSION_MAX incompatible with CURL_SSLVERSION"));
    }
    Ok((
        least.or((most < Version::Tls12).then_some(Version::Tls10)),
        most,
    ))
}

/// Whether a name is one of a key in a token (RFC 7512), and not of a file.
fn token(name: &[u8]) -> bool {
    name.get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case(b"pkcs11:"))
}
/// The file and the password of --cert, where "\:" is a colon of the name.
pub(crate) fn certificate(value: &[u8]) -> (Vec<u8>, Option<&[u8]>) {
    if token(value) {
        return (value.to_vec(), None);
    }
    let mut name = Vec::new();
    let mut at = 0;
    while let Some(&byte) = value.get(at) {
        at += 1;
        match byte {
            b':' => return (name, Some(&value[at..]).filter(|own| !own.is_empty())),
            b'\\' if matches!(value.get(at), Some(b':' | b'\\')) => {
                name.push(value[at]);
                at += 1;
            }
            _ => name.push(byte),
        }
    }
    (name, None)
}
/// The password for the key: that of --pass or of --cert, the last of which
/// counts.
pub(crate) fn password(opts: &Options, side: Side) -> Option<Vec<u8>> {
    let names: Vec<&str> = ["cert", "pass"]
        .map(|name| side.name(name))
        .into_iter()
        .flatten()
        .collect();
    let given = opts.uses(&names).filter_map(|given| {
        let value = given.value?;
        if Some(given.name) == side.name("pass") {
            return Some(value);
        }
        certificate(value).1
    });
    given.last().map(<[u8]>::to_vec)
}
const WEAK: &str = "error:0A00018F:SSL routines::ee key too small";
/// The certificate of --cert and the key of --key, which can share a file. `short`
/// tells whether 1024 bits are enough for the key.
fn identity(opts: &Options, side: Side, short: bool) -> Result<Option<Identity>> {
    let Some(value) = side.get(opts, "cert").filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let (name, _) = certificate(value);
    let kind = |name| side.get(opts, name).unwrap_or(b"PEM");
    let shown = |text: &[u8]| String::from_utf8_lossy(text).into_owned();
    let read = |name: &[u8]| std::fs::read(OsStr::from_bytes(name));
    let (own, secret) = (kind("cert-type"), kind("key-type"));
    // The reference needs a library for tokens that Debian's curl comes without.
    const TOKEN: Error = (58, "Failed to initialize provider: error:12800067:DSO support routines::could not load the shared library");
    let der = match &own.to_ascii_uppercase()[..] {
        b"PEM" if token(&name) => return Err(TOKEN),
        b"PEM" => false,
        b"DER" => true,
        b"P12" => {
            let found = package(&name, read(&name), password(opts, side))?;
            if !short && found.weak() {
                let text = "could not load PKCS12 client certificate, OpenSSL error";
                return Err(message(58, format!("{text} {WEAK}")));
            }
            return match &secret.to_ascii_uppercase()[..] {
                b"PEM" | b"DER" | b"ENG" | b"PROV" | b"P12" => Ok(Some(found)),
                _ => Err((58, "not supported file type for private key")),
            };
        }
        b"ENG" => return Err((58, "crypto engine not set, cannot load certificate")),
        b"PROV" => return Err((58, "crypto provider not set, cannot load certificate")),
        _ => {
            let text = format!("not supported file type '{}' for certificate", shown(own));
            return Err(message(58, text));
        }
    };
    let unread = |why: &str| {
        let (kind, name) = (if der { "ASN1" } else { "PEM" }, shown(&name));
        let text = format!("could not load {kind} client certificate from {name}, OpenSSL error {why}, (no key found, wrong pass phrase, or wrong file format?)");
        message(58, text)
    };
    let wrong = if der {
        "error:068000A8:asn1 encoding routines::wrong tag"
    } else {
        "error:0480006C:PEM routines::no start line"
    };
    let chain = read(&name).map_err(|error| {
        let code = 0x8000_0000 | error.raw_os_error().unwrap_or(0).unsigned_abs();
        unread(&format!(
            "error:{code:08X}:system library::{}",
            reason(&error)
        ))
    })?;
    if (chain.first() == Some(&48)) != der {
        return Err(unread(wrong));
    }
    let key = side.get(opts, "key").unwrap_or(&name);
    let locked = match &secret.to_ascii_uppercase()[..] {
        b"PEM" if token(key) => return Err(TOKEN),
        b"PEM" => false,
        b"DER" => true,
        b"P12" => return Err((58, "file type P12 for private key not supported")),
        b"ENG" => return Err((58, "crypto engine not set, cannot load private key")),
        b"PROV" => return Err((58, "crypto provider not set, cannot load private key")),
        _ => return Err((58, "not supported file type for private key")),
    };
    let closed = || {
        let (key, kind) = (shown(key), shown(secret));
        message(
            58,
            format!("unable to set private key file: '{key}' type {kind}"),
        )
    };
    let text = read(key).ok();
    let text = text.filter(|text| (text.first() == Some(&48)) == locked);
    let text = text.ok_or_else(closed)?;
    let mut ask = || password(opts, side).or_else(crate::login::phrase);
    let found = Identity::open(&chain, &text, &mut ask);
    if !short && found.as_ref().is_ok_and(Identity::weak) {
        return Err(unread(WEAK));
    }
    found.map(Some).map_err(|error| match error {
        IdentityError::Certificate => unread(wrong),
        IdentityError::Key | IdentityError::Encrypted | IdentityError::Mismatch => closed(),
    })
}
/// The key and the certificates of a PKCS #12 file.
fn package(name: &[u8], raw: io::Result<Vec<u8>>, password: Option<Vec<u8>>) -> Result<Identity> {
    let name = String::from_utf8_lossy(name);
    let raw = raw.map_err(|_| message(58, format!("could not open PKCS12 file '{name}'")))?;
    let found = Identity::package(&raw, &password.unwrap_or_default());
    found.map_err(|why| match why {
        Shut::Broken => message(58, format!("error reading PKCS12 file '{name}'")),
        Shut::Seal => (58, "could not parse PKCS12 file, check password, OpenSSL error error:11800071:PKCS12 routines::mac verify failure"),
        Shut::Password => (58, "could not parse PKCS12 file, check password, OpenSSL error error:1C800064:Provider routines::bad decrypt"),
        Shut::Unsupported => (58, "could not parse PKCS12 file, check password, OpenSSL error error:0308010C:digital envelope routines::unsupported"),
        Shut::Missing => (58, "could not load PKCS12 client certificate, OpenSSL error error:0A0C0102:SSL routines::passed a null parameter"),
    })
}

/// An error that -v tells once more, as the original does.
fn twice(code: u8, text: String) -> Error {
    trace::info(&text);
    message(code, text)
}
/// Where the system keeps authorities. On macOS it answers for itself.
const STORE: &str = "/etc/ssl/certs";

/// The authorities that --cacert and --capath name, or else, for a server,
/// those of the variables that curl(1) lists. Each of the two stands in for one
/// half of the system's, a file and a directory. None leaves it to the system.
fn authorities(opts: &Options, side: Side) -> Result<Option<Authorities>> {
    let set = |name: &str| {
        let value = std::env::var_os(name)?.as_bytes().to_vec();
        Some(value).filter(|value| !value.is_empty())
    };
    let own = |name| side.get(opts, name).map(<[u8]>::to_vec);
    let (mut file, mut directory) = (own("cacert"), own("capath"));
    if file.is_none() && directory.is_none() && side == Side::Server {
        file = set("CURL_CA_BUNDLE");
        if file.is_none() {
            file = set("SSL_CERT_FILE");
            directory = set("SSL_CERT_DIR");
        }
    }
    let read = |name: &[u8]| {
        let text = std::fs::read(OsStr::from_bytes(name)).ok();
        text.and_then(|text| Authorities::read(&text))
    };
    let store = !cfg!(target_os = "macos");
    let (bundle, hashes) = match store {
        true => (format!("{STORE}/ca-certificates.crt"), STORE),
        false => ("none".to_string(), "none"),
    };
    let shown = |name: &Option<Vec<u8>>, own: &str| {
        let name = name.as_ref().map(|name| String::from_utf8_lossy(name));
        name.map_or_else(|| own.to_string(), Into::into)
    };
    let tell = || {
        // FreeBSD's store is a directory alone.
        let there = !cfg!(target_os = "freebsd") || std::path::Path::new(&bundle).exists();
        let own = if there { &bundle } else { "none" };
        trace::info(&format!(" CAfile: {}", shown(&file, own)));
        trace::info(&format!(" CApath: {}", shown(&directory, hashes)));
    };
    // On Linux the file has to be there, as with the original.
    let own = Some(bundle.clone().into_bytes()).filter(|_| cfg!(target_os = "linux"));
    let mut roots = match (file.as_ref().or(own.as_ref()), &directory) {
        (None, None) => match store.then(|| read(bundle.as_bytes())) {
            // Without the file, whatever the system has.
            Some(None) => {
                tell();
                return Ok(None);
            }
            Some(Some(roots)) => roots,
            None => return Ok(None),
        },
        (Some(name), _) => read(name).ok_or_else(|| {
            let name = String::from_utf8_lossy(name);
            twice(77, format!("error setting certificate file: {name}"))
        })?,
        (None, Some(_)) => {
            let found = store.then(|| read(bundle.as_bytes()));
            found.flatten().unwrap_or_default()
        }
    };
    tell();
    let usual = store.then_some(STORE.as_bytes());
    let directory = directory.as_deref().or(usual).into_iter();
    for name in directory.flat_map(|names| names.split(|b| *b == b':')) {
        let name = std::path::Path::new(OsStr::from_bytes(name));
        roots.join(Authorities::hashed(name));
    }
    Ok(Some(roots))
}

/// The lists of revoked certificates of --crlfile.
fn revoked(opts: &Options, side: Side) -> Result<Option<Revocations>> {
    let Some(name) = side.get(opts, "crlfile") else {
        return Ok(None);
    };
    let text = std::fs::read(OsStr::from_bytes(name)).ok();
    let found = text.and_then(|text| Revocations::read(&text));
    let name = String::from_utf8_lossy(name);
    let found = found.ok_or_else(|| twice(82, format!("error loading CRL file: {name}")))?;
    trace::info("successfully loaded CRL file:");
    trace::info(&format!("  CRLfile: {name}"));
    Ok(Some(found))
}

/// Who may vouch for the other end. `then` runs once the authorities are read.
pub(crate) fn grounds(opts: &Options, side: Side, then: impl FnOnce()) -> Result<Grounds> {
    let anyone = side.has(opts, "insecure");
    let authorities = match anyone {
        true => None,
        false => authorities(opts, side)?,
    };
    then();
    Ok(Grounds {
        anyone,
        authorities,
        revoked: revoked(opts, side)?,
    })
}

/// Refuse a certificate for another name than that of the server.
fn named(met: &Met, host: &[u8]) -> Result<()> {
    let naming = met.named(host);
    shown::matched(&naming, host);
    if naming.fits() {
        return Ok(());
    }
    let shown = |text: &[u8]| String::from_utf8_lossy(text).into_owned();
    let kind = match bu_tls::address(host) {
        None => "hostname",
        Some(std::net::IpAddr::V4(_)) => "ipv4 address",
        Some(std::net::IpAddr::V6(_)) => "ipv6 address",
    };
    let host = shown(host);
    Err(message(
        60,
        match naming {
            Naming::Uncommon(name) => {
                // The name comes from the server, whoever that is.
                let name = shown(&bu_tls::printable(&name));
                format!("SSL: certificate subject name '{name}' does not match target hostname '{host}'")
            }
            Naming::Nameless => "SSL: unable to obtain common name from peer certificate".into(),
            _ => format!(
                "SSL: no alternative certificate subject name matches target {kind} '{host}'"
            ),
        },
    ))
}

const LOST: Error = (35, "TLS connect error: the connection ended");
/// What ties a login to a connection whose server showed these certificates (RFC 5929).
pub(crate) fn binding(certificates: &[Vec<u8>]) -> Vec<u8> {
    let own = certificates.first().and_then(|own| bu_tls::endpoint(own));
    own.map_or(Vec::new(), |own| {
        [b"tls-server-end-point:", &own[..]].concat()
    })
}
/// The issuer does not know the certificate.
pub(crate) const UNKNOWN: Error = (91, "SSL server certificate status verification FAILED");
/// Refuse a certificate whose issuer does not vouch for it, for --cert-status.
fn vouched(met: &Met, anyone: bool) -> Result<()> {
    // The names of RFC 6960 section 4.2.1, and of RFC 5280 section 5.3.1.
    const REFUSALS: [&str; 7] = [
        "successful",
        "malformedrequest",
        "internalerror",
        "trylater",
        "(UNKNOWN)",
        "sigrequired",
        "unauthorized",
    ];
    const REASONS: [&str; 11] = [
        "unspecified",
        "keyCompromise",
        "cACompromise",
        "affiliationChanged",
        "superseded",
        "cessationOfOperation",
        "certificateHold",
        "(UNKNOWN)",
        "removeFromCRL",
        "privilegeWithdrawn",
        "aACompromise",
    ];
    let name = |names: &[&'static str], code: u8| {
        let name = names.get(usize::from(code));
        name.copied().unwrap_or("(UNKNOWN)")
    };
    let state = |text: &str| trace::info(&format!("SSL certificate status: {text}"));
    let status = met
        .status()
        .map_err(|_| (91, "No OCSP response received"))?;
    Err(match status {
        Status::Missing => (91, "No OCSP response received"),
        Status::Broken => (91, "Invalid OCSP response"),
        Status::Refused(code) => {
            let name = name(&REFUSALS, code);
            message(91, format!("Invalid OCSP response status: {name} ({code})"))
        }
        // With -k there is no authority to count on.
        _ if anyone => (91, "OCSP response verification failed"),
        Status::Good => {
            state("good (0)");
            return Ok(());
        }
        Status::Revoked(why) => {
            state("revoked (1)");
            let (name, code) = match why {
                Some(code) => (name(&REASONS, code), i32::from(code)),
                None => ("(UNKNOWN)", -1),
            };
            message(
                91,
                format!("SSL certificate revocation reason: {name} ({code})"),
            )
        }
        Status::Unknown => {
            state("unknown (2)");
            UNKNOWN
        }
        Status::Unsigned => (91, "OCSP response verification failed"),
        Status::NoIssuer => (91, "Error computing OCSP ID"),
        Status::Other => (91, "Could not find certificate ID in OCSP response"),
        Status::Stale => (91, "OCSP response has expired"),
    })
}

/// Tell about the certificate of the other end, and check what the handshake
/// left to do. The number, one of verify(1ssl), is what is wrong with it.
pub(crate) fn check(opts: &Options, side: Side, host: &[u8], met: &Met) -> (u8, Result<()>) {
    let anyone = side.has(opts, "insecure");
    let sheet = met.certificates().first().filter(|_| trace::on());
    let sheet = sheet.and_then(|raw| Sheet::read(raw));
    shown::subject(sheet.as_ref(), side == Side::Proxy);
    let mut verdict = 0;
    if anyone {
        verdict = met.trouble().unwrap_or(1);
        shown::issuer(met, sheet.as_ref(), Some(verdict));
    } else {
        if let Err(error) = named(met, host) {
            return (1, Err(error));
        }
        shown::issuer(met, sheet.as_ref(), None);
    }
    // The issuer vouched for the certificate of a session when it began.
    if side.has(opts, "cert-status") && !met.resumed() {
        if let Err(error) = vouched(met, anyone) {
            return (verdict, Err(error));
        }
    }
    let pin = side.get(opts, "pinnedpubkey");
    if pin.is_some_and(|pin| pin.starts_with(b"sha256//")) && trace::on() {
        let hash = bu_http::auth::base64(&bu_tls::pin::hash(&met.public_key()));
        let hash = String::from_utf8_lossy(&hash);
        trace::info(&format!(" public key hash: sha256//{hash}"));
    }
    if pin.is_some_and(|pin| !bu_tls::pin::matches(pin, &met.public_key())) {
        let error = (90, "SSL: public key does not match pinned public key");
        return (verdict, Err(error));
    }
    (verdict, Ok(()))
}
/// The error of a certificate that no one vouches for, and why that is.
pub(crate) fn untrusted(reason: Reason) -> (u8, Error) {
    let verdict = match reason {
        Reason::Path(code) => code,
        _ => 1,
    };
    let text = format!("SSL certificate problem: {}", reason.text());
    (verdict, message(60, text))
}

/// Who is at the other end of TLS.
pub(crate) struct Peer<'a> {
    pub(crate) side: Side,
    /// Whether the connection has TLS of its own, to a proxy.
    pub(crate) inner: bool,
    /// Whether it is the server or the proxy of the user, and not a server that
    /// a redirect names. It alone sees the certificate of --cert and the login of
    /// --tlsuser.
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
        const OWN: [&str; 11] = [
            "cert-status",
            "curves",
            "proxy-tlsv1",
            "sigalgs",
            "tls-earlydata",
            "tls-max",
            "tlsv1",
            "tlsv1.0",
            "tlsv1.1",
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
            _ => Some(list[at].1.clone()),
        }
    }
    /// Each connection that has sessions of its own can count on them for as long
    /// as it is there, however many others there are.
    fn keep(&self, key: &Key, session: Session) {
        const MOST: usize = 25;
        let mut list = held(&self.0);
        if session.version() != Version::Tls13 {
            list.retain(|(own, _)| own != key);
        }
        list.insert(0, (key.clone(), session));
        let mut count = 0;
        list.retain(|(own, _)| {
            count += usize::from(own.only == key.only);
            own.only != key.only || count <= MOST
        });
    }
    /// Forget the sessions of one connection.
    pub(crate) fn forget(&self, id: u64) {
        held(&self.0).retain(|(own, _)| own.only != Some(id));
    }
}
/// Puts the sessions of a connection where the next one finds them, if that may
/// be, and tells what goes on.
struct Keeper(Arc<Sessions>, Option<Key>);
impl Watch for Keeper {
    fn session(&self, session: Session) {
        if let Some(key) = &self.1 {
            self.0.keep(key, session);
        }
    }
    fn piece(&self, out: bool, version: Version, piece: Piece, data: &[u8]) {
        shown::piece(out, version, piece, data);
    }
    fn farewell(&self, begins: bool) {
        trace::hush(begins);
    }
}
/// The session to take up again with this server, if there is one.
pub(crate) fn recall(opts: &Options, peer: &Peer) -> Option<Box<Session>> {
    if opts.lacks("sessionid") {
        return None;
    }
    let session = peer.sessions.take(&Key::new(opts, peer))?;
    Some(Box::new(session))
}

/// TLS over a connection, trusting the system's authorities, those that the
/// user names, or with -k anyone.
pub(crate) fn secure(
    opts: &Options,
    peer: &Peer,
    wire: Wire,
    info: &mut Report,
) -> Result<Client<Wire>> {
    resume(opts, peer, recall(opts, peer), wire, info)
}
/// TLS that takes up a session, if there is one.
pub(crate) fn resume(
    opts: &Options,
    peer: &Peer,
    session: Option<Box<Session>>,
    wire: Wire,
    info: &mut Report,
) -> Result<Client<Wire>> {
    // Until there is an answer, no one vouches for the other end.
    match peer.side {
        Side::Server => info.verdicts.0 = 1,
        Side::Proxy => info.verdicts.1 = 1,
    }
    let terms = Terms::read(opts, peer)?;
    begin(opts, peer, terms, session, None, wire, info)
}
/// What the options leave of TLS, and the certificate of the user.
pub(crate) struct Terms {
    versions: (Version, Option<Version>),
    limits: Limits,
    identity: Option<Identity>,
}
impl Terms {
    pub(crate) fn read(opts: &Options, peer: &Peer) -> Result<Self> {
        let (least, most) = versions(opts, peer.side)?;
        let mut limits = Limits::read(opts, peer)?;
        // Those before TLS 1.2 are weak. They take a name, and the lowest level
        // too, as in Debian, which leaves no version when only they are named.
        let least = least.unwrap_or(Version::Tls12);
        let least = match limits.level {
            0 => least,
            _ => least.max(Version::Tls12),
        };
        let versions = (least, Some(most).filter(|most| *most >= least));
        let identity = match peer.own {
            true => identity(opts, peer.side, limits.level < 2)?,
            false => None,
        };
        limits.finish(opts, peer)?;
        if limits.bare && (most == Version::Tls13 || limits.suites.is_empty()) {
            // The original does without a connection, even with other versions. An empty list
            // would mean the usual suites, which the user did not ask for.
            limits.suites = vec![0];
        }
        Ok(Self {
            versions,
            limits,
            identity,
        })
    }
    /// Whether TLS 1.3 is among the versions.
    pub(crate) fn modern(&self) -> bool {
        self.versions.1 == Some(Version::Tls13)
    }
    /// The settings that come from here. Those about the server are up to the
    /// caller.
    pub(crate) fn settings(&self, opts: &Options, side: Side) -> bu_tls::Settings<'_> {
        let limits = &self.limits;
        let login = limits.login.as_ref();
        bu_tls::Settings {
            identity: self.identity.as_ref(),
            oldest: self.versions.0,
            suites: &limits.suites,
            groups: &limits.groups.0,
            shares: &limits.groups.1,
            short: limits.level < 2,
            schemes: &limits.schemes,
            // What the certificate says of the name goes to the user.
            unnamed: true,
            status: side.has(opts, "cert-status"),
            keys: bu_tls::KeyLog::environment(),
            login: login.map(|(name, password)| (&name[..], &password[..])),
            ..bu_tls::Settings::default()
        }
    }
}
/// What goes ahead of the handshake, and what to do once it is out.
pub(crate) struct Early<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) sent: &'a dyn Fn(),
}
/// The same with bytes that go ahead of the handshake, if there are any. The
/// user has seen then what the session is.
pub(crate) fn begin(
    opts: &Options,
    peer: &Peer,
    terms: Terms,
    session: Option<Box<Session>>,
    early: Option<Early>,
    mut wire: Wire,
    info: &mut Report,
) -> Result<Client<Wire>> {
    let side = peer.side;
    if let Some(session) = session.as_ref().filter(|_| early.is_none()) {
        // The reference keeps no protocol for a session of TLS 1.2.
        let name = session.protocol();
        let name = name.filter(|_| session.version() == Version::Tls13);
        let name = String::from_utf8_lossy(name.unwrap_or(b"-"));
        trace::info(&format!("SSL reusing session with ALPN '{name}'"));
    }
    if !peer.protocols.is_empty() && early.is_none() {
        let offered = peer.protocols.join(&b","[..]);
        let offered = String::from_utf8_lossy(&offered);
        trace::info(&format!("ALPN: curl offers {offered}"));
    }
    let grounds = |count: usize| {
        if count > 0 {
            trace::info(&format!("SSL sending {count} bytes of early data"));
        }
        grounds(opts, side, || {
            if let Some(early) = &early {
                (early.sent)();
            }
        })
    };
    let Some(newest) = terms.versions.1 else {
        // No version is left to speak, which the other end hears too.
        let refusal = [21, 3, 1, 0, 2, 2, 70];
        shown::piece(true, Version::Tls13, Piece::Header, &refusal[..5]);
        shown::piece(true, Version::Tls13, Piece::Alert, &refusal[5..]);
        let _ = wire.write_all(&refusal);
        grounds(0)?;
        return Err((
            35,
            "TLS connect error: error:0A0000BF:SSL routines::no protocols available",
        ));
    };
    // Reading the authorities can wait until the first message is out.
    let unread = Cell::new(None);
    let find = |count| {
        grounds(count).map_err(|error| {
            unread.set(Some(error));
            io::Error::other(error.1)
        })
    };
    let kept = !opts.lacks("sessionid");
    let keeper = Keeper(peer.sessions.clone(), kept.then(|| Key::new(opts, peer)));
    let keeper: Arc<dyn Watch> = Arc::new(keeper);
    let settings = bu_tls::Settings {
        trust: Trust::Later(&find),
        protocols: peer.protocols,
        newest,
        session: session.as_deref(),
        early: early.as_ref().map(|early| early.data),
        watch: Some(&keeper),
        ..terms.settings(opts, side)
    };
    let client = Client::connect(wire, peer.server.0, &settings);
    let verdict = match side {
        Side::Server => &mut info.verdicts.0,
        Side::Proxy => &mut info.verdicts.1,
    };
    let client = client.map_err(|e| match Fault::of(&e) {
        _ if unread.get().is_some() => unread.get().unwrap_or(LOST),
        // The reference loses the reason when its own alert went out through
        // TLS to a proxy, and ends with the status of a failed handshake.
        Some(Fault::Untrusted(reason)) => {
            let error;
            (*verdict, error) = untrusted(reason);
            if peer.inner {
                *verdict = 1;
                trace::info(error.1);
                return (35, "TLS connect error: error:00000000:lib(0)::reason(0)");
            }
            error
        }
        // The original reads them even so.
        Some(Fault::NoSuite) => {
            let error = shown::failed(&e).unwrap_or(LOST);
            grounds(0).err().unwrap_or(error)
        }
        _ if e.kind() == io::ErrorKind::NotFound => {
            message(77, format!("error setting certificate file: {e}"))
        }
        _ => match shown::failed(&e) {
            Some(error) => error,
            None if transport(e) == TIME => TIME,
            None => LOST,
        },
    })?;
    shown::agreed(&client, !peer.protocols.is_empty(), early.is_some());
    // The request is made for this protocol.
    if early.is_some() && client.protocol().unwrap_or(b"http/1.1") != peer.protocols[0] {
        return Err((
            35,
            "the server does not go on with the protocol of the session",
        ));
    }
    if !client.resumed() {
        info.certificates = client.certificates().to_vec();
    }
    if client.certificates().is_empty() {
        // The password alone vouches for the server, which has no name then.
        *verdict = 1;
        if !side.has(opts, "insecure") {
            return Err((60, "SSL: could not get peer certificate"));
        }
        client.keep();
        return Ok(client);
    }
    let good;
    (*verdict, good) = check(opts, side, peer.server.0, &client);
    good?;
    if client.ahead() > 0 {
        shown::early(client.early());
    }
    // A later connection counts on all of the above.
    client.keep();
    Ok(client)
}
impl Stream for Client<Wire> {
    fn quiet(&mut self) -> bool {
        Client::quiet(self)
    }
    fn waits(&mut self) -> bool {
        self.get_mut().waits()
    }
    fn holds(&mut self) -> bool {
        self.get_mut().holds()
    }
}

/// TLS_AES_128_CCM_8_SHA256, the suite of TLS 1.3 with a short tag.
const SHORT: u16 = 0x1305;
/// What the user leaves of the suites, the groups, and the signatures.
struct Limits {
    suites: Vec<u16>,
    /// Whether a list is there for TLS 1.3 that leaves none of its suites.
    bare: bool,
    /// Those to offer, and those to send a key for.
    groups: (Vec<u16>, Vec<u16>),
    schemes: Vec<u16>,
    /// The security level. Below 2, keys of 1024 bits are enough, and only 0 lets
    /// in versions before TLS 1.2 and suites with short tags.
    level: u8,
    /// The name and the password of a login in the handshake.
    login: Option<(Vec<u8>, Vec<u8>)>,
}
impl Limits {
    /// The suites.
    fn read(opts: &Options, peer: &Peer) -> Result<Self> {
        use bu_tls::names;
        let side = peer.side;
        let bad = |what: &str, list: &[u8]| {
            let list = String::from_utf8_lossy(list);
            message(59, format!("failed setting {what}: {list}"))
        };
        let given = |name| side.get(opts, name).filter(|list: &&[u8]| !list.is_empty());
        let mut limits = Self {
            suites: Vec::new(),
            bare: false,
            groups: Default::default(),
            schemes: Vec::new(),
            level: 2,
            login: None,
        };
        // QUIC has no use for the suites of TLS 1.2.
        let quic = peer.protocols == [bu_http3::NAME];
        let older = given("ciphers").filter(|_| !quic);
        let modern = given("tls13-ciphers");
        if older.is_some() || modern.is_some() {
            // The list for one version leaves the suites of the other.
            for (list, version) in [(older, Version::Tls12), (modern, Version::Tls13)] {
                let own = match (list, version) {
                    (None, _) => names::usual(version),
                    (Some(list), Version::Tls13) => {
                        let own = names::modern_suites(list);
                        let mut own = own.ok_or_else(|| bad("TLS 1.3 cipher suite", list))?;
                        own.retain(|id| limits.level == 0 || *id != SHORT);
                        limits.bare = own.is_empty();
                        own
                    }
                    (Some(list), _) => {
                        let own = names::older_suites(list);
                        let own = own.ok_or_else(|| bad("cipher list", list))?;
                        limits.level = own.1;
                        own.0
                    }
                };
                limits.suites.extend(own);
                if let Some(list) = list {
                    let title = match version {
                        Version::Tls13 => "TLS 1.3 cipher",
                        _ => "Cipher",
                    };
                    let list = String::from_utf8_lossy(list);
                    trace::info(&format!("{title} selection: {list}"));
                }
            }
        }
        Ok(limits)
    }
    /// The rest of it, once the certificate of the user is there.
    fn finish(&mut self, opts: &Options, peer: &Peer) -> Result<()> {
        use bu_tls::names;
        let side = peer.side;
        let quoted = |what: &str, list: &[u8]| {
            let list = String::from_utf8_lossy(list);
            message(59, format!("failed setting {what}: '{list}'"))
        };
        let given = |name| side.get(opts, name).filter(|list: &&[u8]| !list.is_empty());
        if let Some(list) = given("curves") {
            let groups = names::groups(list);
            self.groups = groups.ok_or_else(|| quoted("curves list", list))?;
        }
        if let Some(list) = given("sigalgs") {
            let schemes = names::schemes(list);
            self.schemes = schemes.ok_or_else(|| quoted("signature algorithms", list))?;
        }
        if let Some(name) = side.get(opts, "tlsuser").filter(|_| peer.own) {
            let shown = String::from_utf8_lossy(name);
            trace::info(&format!("Using TLS-SRP username: {shown}"));
            if !(1..256).contains(&name.len()) {
                return Err((43, "Unable to set SRP username"));
            }
            let password = side.get(opts, "tlspassword");
            let password = password.ok_or((43, "failed setting SRP password"))?;
            self.login = Some((name.to_vec(), password.to_vec()));
            if given("ciphers").is_none() {
                trace::info("Setting cipher list SRP");
                if self.suites.is_empty() {
                    self.suites = names::usual(Version::Tls13);
                }
                let older = names::usual(Version::Tls12);
                self.suites.retain(|suite| !older.contains(suite));
                let own = names::older_suites(b"SRP");
                self.suites.extend(own.unwrap_or_default().0);
            }
        }
        Ok(())
    }
}

#[test]
fn a_colon_ends_the_name_of_a_certificate() {
    for (value, name, password) in [
        ("a.pem", "a.pem", None),
        ("a.pem:", "a.pem", None),
        ("a.pem:pass:word", "a.pem", Some("pass:word")),
        (r"C\:\\a.pem:x", r"C:\a.pem", Some("x")),
        (r"a\b", r"a\b", None),
    ] {
        let found = (name.as_bytes().to_vec(), password.map(str::as_bytes));
        assert_eq!(certificate(value.as_bytes()), found);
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

/// Connections that each have a session leave each other's alone, and the others
/// share the room that there is.
#[test]
fn sessions_of_many_connections() {
    let sessions = Sessions::default();
    let key = |only, port| Key {
        proxy: false,
        own: false,
        host: b"h.test".to_vec(),
        port,
        only,
        options: Vec::new(),
    };
    for id in 0..60 {
        sessions.keep(&key(Some(id), 21), bu_tls::fixture::session());
        sessions.keep(&key(None, id as u16), bu_tls::fixture::session());
    }
    let own = (0..60).filter(|id| sessions.take(&key(Some(*id), 21)).is_some());
    assert_eq!(own.count(), 60);
    let others = (0..60).filter(|port| sessions.take(&key(None, *port)).is_some());
    assert_eq!(others.collect::<Vec<_>>(), (35..60).collect::<Vec<_>>());
    sessions.forget(3);
    assert!(sessions.take(&key(Some(3), 21)).is_none());
    assert!(sessions.take(&key(Some(4), 21)).is_some());
}
