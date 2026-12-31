//! What gpg gets from others: from key servers (draft-gallagher-openpgp-hkp), from the Web Key
//! Directory of a domain (draft-koch-openpgp-webkey-service), from records of the domain name system
//! (RFC 7929 and RFC 4398), and from a plain address. The settings are those of dirmngr.conf.
use crate::{
    ldap::{self, Place, Session, Tls as When},
    options::Settings,
};
use bu_assuan::place::spelled;
use bu_dns::Client as Names;
use bu_http::{
    auth::basic_field,
    url::{Scheme, Url},
    Request, Response,
};
use bu_inet::{socks, Family, Resolver};
use bu_pgp::{
    algorithm::Hash,
    files,
    keyblock::{Keyblock, State},
    options::{file, flag, number, value, Given, Known},
    ring::Who,
    say::{hex, shown, Console, Failure, Result},
};
use bu_tls::{Authorities, Client as Tls, Fault, Settings as TlsSettings, Trust};
use std::{
    cell::RefCell,
    collections::HashMap,
    io::{self, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};

/// The front of the codes for what a server did, and of those that the system gave.
const NET: u32 = 10 << 24;
const SYSTEM: u32 = NET | 0x8000;
/// The most bytes of an answer, and the longest time for all of it.
const MOST: u64 = 32 << 20;
const LONGEST: Duration = Duration::from_secs(300);
/// How often an answer may name another place.
const MOVES: usize = 5;
/// The usual server of the original of Debian.
const USUAL: &str = "hkps://keys.openpgp.org";
/// Where a Tor on this machine listens.
const TOR: [u16; 2] = [9050, 9150];

pub fn no_data() -> Failure {
    Failure::new("No data", NET + 58)
}
fn no_server() -> Failure {
    Failure::new("No keyserver available", NET + 186)
}
fn no_host() -> Failure {
    Failure::new("Unknown host", NET + 49)
}
fn bad_address() -> Failure {
    Failure::new("Syntax error in URI", NET + 46)
}
/// Whether a failure says that nothing is there, and not that somebody could not be asked.
pub fn is_nothing(e: &Failure) -> bool {
    e.code == NET + 58
}

/// The options of dirmngr.conf that change something here, and those for what gpg never asks: the
/// certificates of others, and the log and the memory of a program that is not here.
const TABLE: &[Known] = &[
    value("keyserver"),
    value("hkp-cacert"),
    value("http-proxy"),
    flag("honor-http-proxy"),
    flag("disable-http"),
    flag("disable-ipv4"),
    flag("disable-ipv6"),
    value("connect-timeout"),
    value("resolver-timeout"),
    flag("use-tor"),
    flag("no-use-tor"),
    value("nameserver"),
    flag("verbose"),
    flag("quiet"),
    flag("no-greeting"),
    value("log-file"),
    value("debug-level"),
    value("debug"),
    flag("debug-all"),
    value("tls-debug"),
    value("gnutls-debug"),
    value("debug-wait"),
    flag("disable-check-own-socket"),
    flag("force"),
    flag("standard-resolver"),
    value("connect-quick-timeout"),
    value("listen-backlog"),
    flag("allow-version-check"),
    flag("disable-ldap"),
    flag("ignore-http-dp"),
    flag("ignore-ldap-dp"),
    flag("ignore-ocsp-service-url"),
    value("ldap-proxy"),
    flag("only-ldap-proxy"),
    value("ldapserverlist-file"),
    value("ldapserver"),
    value("ldaptimeout"),
    flag("add-servers"),
    flag("allow-ocsp"),
    value("ocsp-responder"),
    value("ocsp-signer"),
    value("ocsp-max-clock-skew"),
    value("ocsp-max-period"),
    value("ocsp-current-period"),
    value("max-replies"),
    value("ignore-cert-extension"),
    value("ignore-crl-extension"),
    value("ignore-cert"),
];

/// What a key server is asked.
#[derive(Clone, Copy)]
pub enum Question<'a> {
    /// A key, by its number, or by the address in one of its names.
    Key(&'a [u8]),
    Mail(&'a [u8]),
    /// Which keys there are for these words, and how a person wrote these.
    Index(&'a [u8], &'a [u8]),
    /// To take a key, whose armored form is this.
    Take(&'a Keyblock, &'a State, &'a [u8]),
}
impl Question<'_> {
    /// What stands behind the name of a server, and what is sent with that.
    fn target(self) -> (String, Option<Vec<u8>>) {
        let get = |own: &str| format!("/pks/lookup?op=get&options=mr&search={own}");
        let own = match self {
            Self::Key(own) => get(&format!("0x{}", hex(own))),
            Self::Mail(own) => get(&escaped(own)) + "&exact=on",
            Self::Index(own, _) => format!(
                "/pks/lookup?op=index&options=mr&fingerprint=on&search={}",
                escaped(own)
            ),
            Self::Take(_, _, raw) => {
                let body = [b"keytext=", bu_http::url::encode(raw).as_slice()].concat();
                return ("/pks/add".to_owned(), Some(body));
            }
        };
        (own, None)
    }
}

/// A key server, as its name says.
pub struct Server {
    /// The server itself, for a person.
    pub page: String,
    asked: Asked,
}
enum Asked {
    Web(Web),
    Ldap(Place),
}
impl Server {
    pub fn read(name: &str) -> Result<Self> {
        let asked = match Place::is_named(name) {
            true => Asked::Ldap(Place::read(name)?),
            false => Asked::Web(Web::read(name)?),
        };
        let page = match &asked {
            Asked::Web(own) => own.page(),
            Asked::Ldap(own) => own.told(),
        };
        Ok(Self { page, asked })
    }
    pub fn is_ldap(&self) -> bool {
        matches!(self.asked, Asked::Ldap(_))
    }
}
/// The name of a server as a person wrote it, without what nobody else should see.
pub fn told(name: &str) -> String {
    let hides = Place::is_named(name) && (name.contains('?') || !name.contains("://"));
    match hides {
        true => Place::read(name).map_or("ldap:".to_owned(), |own| own.told()),
        false => name.to_owned(),
    }
}
/// One that speaks HTTP.
#[derive(Clone, Debug, PartialEq)]
struct Web {
    secure: bool,
    host: Vec<u8>,
    /// None for the usual one, for which the domain name system may name another place.
    port: Option<u16>,
}
impl Web {
    /// `scheme:[//]name[:port]`, where HKP is the usual scheme.
    fn read(name: &str) -> Result<Self> {
        let (scheme, rest) = match name.split_once("://") {
            Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
            None => match name.split_once(':') {
                Some((own, rest)) if matches!(own, "hkp" | "hkps") => (own.to_owned(), rest),
                _ => ("hkp".to_owned(), name),
            },
        };
        let secure = match &scheme[..] {
            "hkp" | "http" => false,
            "hkps" | "https" => true,
            _ => return Err(no_server()),
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let place = &rest[..end];
        if place.is_empty() {
            return Err(no_host());
        }
        let url = Url::parse([b"http://", place.as_bytes()].concat().as_slice());
        let url = url.map_err(|_| bad_address())?;
        let bare = place.rsplit(']').next().unwrap_or(place);
        // A page server has a port of its own.
        let port = match (bare.contains(':'), &scheme[..]) {
            (true, _) => Some(url.port),
            (false, "http") => Some(80),
            (false, "https") => Some(443),
            _ => None,
        };
        Ok(Self {
            secure,
            host: url.host,
            port,
        })
    }
    fn url(&self, target: &[u8]) -> Url {
        let usual = if self.secure { 443 } else { 11371 };
        let port = self.port.unwrap_or(usual);
        address(self.secure, &self.host, port, target)
    }
    fn page(&self) -> String {
        let own = self.url(b"/");
        let scheme = if self.secure { "https" } else { "http" };
        format!("{scheme}://{}", shown(&own.authority))
    }
}
fn address(secure: bool, host: &[u8], port: u16, target: &[u8]) -> Url {
    let (scheme, usual) = match secure {
        true => (Scheme::Https, 443),
        false => (Scheme::Http, 80),
    };
    let mut authority = match host.contains(&b':') {
        true => [b"[", host, b"]"].concat(),
        false => host.to_vec(),
    };
    if port != usual {
        authority.extend(format!(":{port}").bytes());
    }
    Url {
        scheme,
        host: host.to_vec(),
        authority,
        port,
        target: target.to_vec(),
        login: None,
    }
}
/// A word within an address, where only what can never mean anything else stays as it is.
pub fn escaped(raw: &[u8]) -> String {
    let safe = |b: &u8| b.is_ascii_alphanumeric() || b"-._~@".contains(b);
    let each = raw.iter().map(|b| match safe(b) {
        true => char::from(*b).to_string(),
        false => format!("%{b:02X}"),
    });
    each.collect()
}

/// A connection that has a last moment.
struct Until {
    stream: TcpStream,
    end: Instant,
    /// The longest time without a word.
    pause: Duration,
}
impl Until {
    fn left(&self) -> io::Result<Duration> {
        let left = self.end.saturating_duration_since(Instant::now());
        match left.is_zero() {
            true => Err(io::ErrorKind::TimedOut.into()),
            false => Ok(left.min(self.pause)),
        }
    }
}
impl Read for Until {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.left()?))?;
        self.stream.read(out)
    }
}
impl Write for Until {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.left()?))?;
        self.stream.write(raw)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
trait Talk: Read + Write {}
impl<T: Read + Write> Talk for T {}

/// What a server said.
struct Answer {
    status: u16,
    /// Where else it wants to be asked.
    moved: Option<Vec<u8>>,
    body: Vec<u8>,
}
/// Another machine that asks in the place of this one.
#[derive(Clone)]
enum Through {
    Nobody,
    Proxy(Url),
    Tor(u16),
}
/// The address of a person, as the ways to a key need it.
pub struct Mail<'a> {
    local: &'a [u8],
    pub domain: Vec<u8>,
}
impl<'a> Mail<'a> {
    pub fn read(mail: &'a [u8]) -> Option<Self> {
        let at = mail.iter().position(|b| *b == b'@')?;
        let domain = bu_idn::ascii(&mail[at + 1..])?;
        let local = &mail[..at];
        Some(Self { local, domain })
    }
    /// What stands for the person in a Web Key Directory.
    pub fn directory_name(&self) -> String {
        spelled(&Hash::SHA1.of(&[self.local]))
    }
}
/// What a CERT record has to say of a key.
#[derive(Debug, PartialEq)]
pub enum Cert {
    Key(Vec<u8>),
    /// Its fingerprint, and where it is.
    Elsewhere(Vec<u8>, Vec<u8>),
}
fn cert(raw: &[u8]) -> Option<Cert> {
    // The kind, the tag of a key, and an algorithm come first.
    let (head, own) = raw.split_at_checked(5)?;
    match u16::from_be_bytes([head[0], head[1]]) {
        3 if !own.is_empty() => Some(Cert::Key(own.to_vec())),
        6 => {
            let (size, own) = own.split_first()?;
            let (print, page) = own.split_at_checked(usize::from(*size))?;
            let any = !(print.is_empty() && page.is_empty());
            any.then(|| Cert::Elsewhere(print.to_vec(), page.to_vec()))
        }
        _ => None,
    }
}

pub struct Net {
    /// The names of those that are asked, in their order.
    pub servers: Vec<String>,
    authorities: Option<Authorities>,
    through: Through,
    limit: Duration,
    /// How long a question for a record may take.
    patience: Duration,
    /// Nobody is asked without TLS.
    only_tls: bool,
    /// How many seconds a server that speaks LDAP may take for a search, or none, and None if no
    /// such server may be asked.
    ldap: Option<u32>,
    family: Family,
    /// The places of the services that were looked for already, by their names.
    known: RefCell<HashMap<String, Vec<(Vec<u8>, u16)>>>,
}
impl Net {
    pub fn new(con: &Console, set: &Settings) -> Result<Self> {
        let path = set.home.join("dirmngr.conf");
        let name = shown(path.as_os_str().as_encoded_bytes());
        let given = match std::fs::read(&path) {
            Ok(raw) => file(TABLE, &raw).map_err(|(line, why)| {
                con.log(format_args!("{name}:{line}: {why}"));
                Failure::new("the settings for servers are not valid", (2 << 24) + 92)
            })?,
            Err(_) => Vec::new(),
        };
        let has = |name: &str| given.iter().any(|own| own.name == name);
        let of = |name: &'static str| given.iter().filter(move |own| own.name == name);
        let last = |name: &'static str| of(name).last().map(|own| own.value.to_string_lossy());
        let mut servers: Vec<String> = match &set.keyserver {
            Some(own) => vec![own.clone()],
            None => {
                let name = |own: &Given| {
                    let own = own.value.to_string_lossy();
                    // The words of a directory can have blanks in them.
                    if Place::is_named(&own) && !own.contains("://") {
                        return own.into_owned();
                    }
                    // Behind a name there may be options, none of which means anything any more.
                    own.split_whitespace().next().unwrap_or_default().to_owned()
                };
                of("keyserver").map(name).collect()
            }
        };
        if servers.is_empty() {
            servers.push(USUAL.to_owned());
        }
        servers.retain(|own| own != "none");
        let mut authorities: Option<Authorities> = None;
        for own in of("hkp-cacert") {
            let path = files::expanded(&own.value);
            let raw = std::fs::read(&path).ok();
            let Some(own) = raw.as_deref().and_then(Authorities::read) else {
                let path = shown(path.as_os_str().as_encoded_bytes());
                con.log(format_args!("no certificate could be read from '{path}'"));
                return Err(Failure::general());
            };
            match &mut authorities {
                Some(all) => all.join(own),
                None => authorities = Some(own),
            }
        }
        let tor = || {
            let is_there = |port: &u16| {
                let place = SocketAddr::from((Ipv4Addr::LOCALHOST, *port));
                bu_inet::connect(place, Some(Duration::from_secs(1))).is_ok()
            };
            TOR.iter().copied().find(is_there)
        };
        let asked = given.iter().rev().find(|own| own.name.ends_with("use-tor"));
        let asked = asked.map(|own| own.name == "use-tor");
        let proxy = match last("http-proxy") {
            Some(own) => Some(own.into_owned()),
            None if has("honor-http-proxy") => std::env::var("http_proxy").ok(),
            None => None,
        };
        let proxy = proxy.filter(|own| !own.is_empty());
        let through = match (asked, proxy) {
            (Some(true), _) => Through::Tor(tor().ok_or_else(|| {
                con.log("WARNING: Tor is not running");
                Failure::new("Connection refused", SYSTEM + 25)
            })?),
            (_, Some(own)) => Through::Proxy(Url::parse(own.as_bytes()).map_err(|_| {
                let own = own.rsplit('@').next().unwrap_or_default();
                con.log(format_args!("'{}' names no proxy", shown(own.as_bytes())));
                bad_address()
            })?),
            (Some(false), None) => Through::Nobody,
            (None, None) => tor().map_or(Through::Nobody, Through::Tor),
        };
        let seconds = |name, usual| {
            let own = last(name).map_or(0, |own| number(own.as_ref().as_ref()));
            Duration::from_secs(match own {
                1..=600 => own as u64,
                _ => usual,
            })
        };
        Ok(Self {
            servers,
            authorities,
            through,
            limit: seconds("connect-timeout", 15),
            patience: seconds("resolver-timeout", 5),
            only_tls: has("disable-http"),
            ldap: (!has("disable-ldap")).then(|| {
                let own = last("ldaptimeout").map(|own| number(own.as_ref().as_ref()));
                own.map_or(15, |own| u32::try_from(own).unwrap_or(0))
            }),
            family: match (has("disable-ipv4"), has("disable-ipv6")) {
                (true, false) => Family::V6,
                (false, true) => Family::V4,
                _ => Family::Any,
            },
            known: RefCell::default(),
        })
    }
    /// What the domain name system has of one kind for a name, and why nobody can say that it is
    /// proven, if that is so: the resolver has to say that it checked the answer by DNSSEC, and the
    /// settings of the system that it and the way to it can be trusted.
    fn records(&self, name: &str, kind: u16) -> (Vec<Vec<u8>>, Option<&'static str>) {
        const CHECKED: u16 = 0x20;
        // Whoever asks through Tor tells nobody else what the question is.
        if matches!(self.through, Through::Tor(_)) {
            return (Vec::new(), None);
        }
        let system = Resolver::load(53);
        let mut client = Names {
            server: SocketAddr::from((Ipv4Addr::LOCALHOST, 53)),
            timeout: self.patience,
            tcp: false,
            edns: true,
            signed: true,
        };
        let reply = client.ask_servers(2, &system.servers, name.as_bytes(), kind, true);
        let Ok(reply) = reply else {
            return (Vec::new(), None);
        };
        let doubt = match reply.flags & CHECKED {
            0 => Some("the resolver does not say that it was checked by DNSSEC"),
            _ if !system.has("trust-ad") => Some("resolv.conf does not say trust-ad"),
            _ => None,
        };
        let own = reply.records.into_iter();
        let own = own.filter(|own| own.section == 0 && own.ty == kind);
        (own.map(|own| own.raw).collect(), doubt)
    }
    /// The places that offer a service in a domain (RFC 2782), the first choice first.
    fn places(&self, service: &str, domain: &[u8]) -> Vec<(Vec<u8>, u16)> {
        let is_number = bu_inet::parse_ip(domain).is_some();
        if is_number || domain == b"localhost" {
            return Vec::new();
        }
        let name = format!("{service}.{}", shown(domain));
        if let Some(own) = self.known.borrow().get(&name) {
            return own.clone();
        }
        let mut all: Vec<_> = self
            .records(&name, 33)
            .0
            .iter()
            .filter_map(|own| place(own))
            .collect();
        all.sort_by_key(|own| (own.0, std::cmp::Reverse(own.1)));
        all.truncate(8);
        let all: Vec<_> = all.into_iter().map(|own| (own.3, own.2)).collect();
        self.known.borrow_mut().insert(name, all.clone());
        all
    }
    /// Keys from a record with a key for a person (RFC 7929). Section 5 allows none that is not
    /// proven.
    pub fn dane(&self, con: &Console, mail: &Mail) -> Result<Vec<u8>> {
        let digest = Hash::SHA256.of(&[mail.local]);
        let hex = digest[..28].iter().map(|b| format!("{b:02x}"));
        let hex: String = hex.collect();
        let name = format!("{hex}._openpgpkey.{}", shown(&mail.domain));
        let (own, doubt) = self.records(&name, 61);
        match doubt {
            _ if own.is_empty() => {}
            None => return Ok(own.concat()),
            Some(why) => con.log(format_args!(
                "the key in the domain name system is not used: {why}"
            )),
        }
        Err(Failure::new("Not found", NET + 27))
    }
    pub fn cert(&self, mail: &Mail) -> Result<Cert> {
        let local = String::from_utf8_lossy(mail.local);
        let name = format!("{local}.{}", shown(&mail.domain));
        let own = self.records(&name, 37).0;
        let own = own.iter().find_map(|own| cert(own));
        own.ok_or_else(|| Failure::new("Not found", NET + 27))
    }
    /// Keys from the Web Key Directory of the domain, with the place that had them.
    pub fn directory(&self, con: &Console, mail: &Mail) -> Result<Vec<u8>> {
        let own = [&b"openpgpkey."[..], &mail.domain].concat();
        let end = format!("hu/{}?l={}", mail.directory_name(), escaped(mail.local));
        let front = "/.well-known/openpgpkey";
        let advanced = match self.through {
            // Only the proxy can tell whether there is such a name.
            Through::Tor(_) => true,
            _ => bu_inet::endpoints_of(&own, 443, self.family).is_ok(),
        };
        if advanced {
            let target = format!("{front}/{}/{end}", shown(&mail.domain).to_lowercase());
            let url = address(true, &own, 443, target.as_bytes());
            let got = self.get(con, &url, None, &[]);
            let is_away = |e: &Failure| !is_nothing(e) && matches!(self.through, Through::Tor(_));
            if !got.as_ref().is_err_and(is_away) {
                return got;
            }
        }
        let url = address(true, &mail.domain, 443, format!("{front}/{end}").as_bytes());
        self.get(
            con,
            &url,
            None,
            &self.places("_openpgpkey._tcp", &mail.domain),
        )
    }
    /// The page at an address that a person gave.
    pub fn page(&self, con: &Console, name: &str) -> Result<Vec<u8>> {
        let Some((scheme, _)) = name.split_once(':') else {
            return Err(bad_address());
        };
        if !matches!(&scheme.to_ascii_lowercase()[..], "http" | "https") {
            return Err(Failure::new("Invalid URI", NET + 47));
        }
        let url = Url::parse_typed(name.as_bytes()).map_err(|_| bad_address())?;
        self.get(con, &url, None, &[])
    }
    /// Ask one key server after the other, until one has an answer.
    pub fn ask(
        &self,
        con: &Console,
        servers: &[String],
        question: Question<'_>,
    ) -> Result<(Vec<u8>, Server)> {
        let mut worst = no_server();
        let (target, body) = question.target();
        for name in servers {
            let server = match Server::read(name) {
                Ok(own) => own,
                Err(e) => {
                    worst = e;
                    continue;
                }
            };
            let got = match &server.asked {
                Asked::Web(web) => {
                    let service = match web.secure {
                        true => "_pgpkey-https._tcp",
                        false => "_pgpkey-http._tcp",
                    };
                    let places = match web.port {
                        Some(_) => Vec::new(),
                        None => self.places(service, &web.host),
                    };
                    self.get(con, &web.url(target.as_bytes()), body.as_deref(), &places)
                }
                Asked::Ldap(place) => self.directory_server(con, place, question),
            };
            match got {
                Ok(own) => return Ok((own, server)),
                Err(e) if is_nothing(&e) => worst = e,
                // One that is away is as good as none.
                Err(e) if e.code & 0x8000 != 0 || e.code == no_host().code => {}
                Err(_) if is_nothing(&worst) => {}
                Err(e) => worst = e,
            }
        }
        Err(worst)
    }

    /// The key servers of a domain that speak LDAP, or the one that it has by custom.
    pub fn directory_servers(&self, domain: &[u8]) -> Vec<String> {
        let own = self.places("_pgpkey-ldap._tcp", domain).into_iter();
        let own = own.map(|(host, port)| format!("ldap://{}:{port}", shown(&host)));
        let mut all: Vec<String> = own.collect();
        if all.is_empty() {
            all.push(format!("ldap://keys.{}", shown(domain)));
        }
        all
    }
    /// The answer of a server that speaks LDAP, in the form of the other ones.
    fn directory_server(
        &self,
        con: &Console,
        place: &Place,
        question: Question<'_>,
    ) -> Result<Vec<u8>> {
        let Some(seconds) = self.ldap else {
            con.log("no server is asked by LDAP, as dirmngr.conf says disable-ldap");
            return Err(Failure::new("Not supported", NET + 60));
        };
        let own = self.asked_ldap(place, seconds, question);
        own.map_err(|e| match Fault::of(&e) {
            Some(own) => {
                con.log(format_args!("{}: {own}", place.told()));
                Failure::general()
            }
            None => failure(e),
        })
    }
    fn asked_ldap(
        &self,
        place: &Place,
        seconds: u32,
        question: Question<'_>,
    ) -> io::Result<Vec<u8>> {
        let url = address(true, &place.host, place.port, b"");
        let stream = match &self.through {
            // Such a proxy is for pages.
            Through::Proxy(_) => self.to(&place.host, place.port)?,
            _ => self.connect(&url, &place.host, place.port)?,
        };
        let pause = match seconds {
            0 => LONGEST,
            own => Duration::from_secs(u64::from(own)),
        };
        let mut stream = Until {
            stream,
            end: Instant::now() + LONGEST,
            pause,
        };
        if place.tls == When::Asked {
            stream = ldap::upgraded(stream)?;
        }
        let stream: Box<dyn Talk> = match place.tls {
            When::Never => Box::new(stream),
            _ => self.secured(stream, &place.host, &[])?,
        };
        let mut session = Session::new(stream, place, seconds, MOST as usize)?;
        let own = match question {
            Question::Key(own) => session.keys(&Who::Id(own.to_vec())),
            Question::Mail(own) => session.keys(&Who::Mail(own.to_ascii_lowercase())),
            Question::Index(_, words) => session.index(&Who::read(words)?),
            Question::Take(block, state, raw) => {
                session.put(block, state, raw).map(|()| Vec::new())
            }
        };
        session.leave();
        let own = own?;
        match question {
            Question::Key(_) | Question::Mail(_) if own.is_empty() => Err(no_data().into()),
            _ => Ok(own),
        }
    }
    /// A connection within TLS.
    fn secured(
        &self,
        stream: Until,
        host: &[u8],
        protocols: &[&[u8]],
    ) -> io::Result<Box<dyn Talk>> {
        let trust = self.authorities.as_ref();
        let settings = TlsSettings {
            trust: trust.map_or(Trust::System, Trust::Only),
            protocols,
            ..TlsSettings::default()
        };
        Ok(Box::new(Tls::connect(stream, host, &settings)?))
    }

    /// The answer of a server. `places` are where it can be instead of where its address says.
    fn get(
        &self,
        con: &Console,
        url: &Url,
        body: Option<&[u8]>,
        places: &[(Vec<u8>, u16)],
    ) -> Result<Vec<u8>> {
        let mut url = url.clone();
        let mut places = places;
        for _ in 0..=MOVES {
            let host = shown(&url.host);
            if self.only_tls && url.scheme != Scheme::Https {
                con.log(format_args!(
                    "{host} is not asked without TLS, as dirmngr.conf says disable-http"
                ));
                return Err(Failure::new("Not supported", NET + 60));
            }
            let got = self
                .once(&url, body, places)
                .map_err(|e| match Fault::of(&e) {
                    Some(own) => {
                        con.log(format_args!("{host}: {own}"));
                        Failure::new("General error", 1)
                    }
                    None => failure(e),
                })?;
            match got.status {
                200..=299 => return Ok(got.body),
                301 | 302 | 303 | 307 | 308 if body.is_none() => {
                    let next = got.moved.ok_or_else(no_data)?;
                    let next = url.resolve(&next).map_err(|_| bad_address())?;
                    // What was asked for in secret is not told to everybody.
                    let falls = url.scheme == Scheme::Https && next.scheme != Scheme::Https;
                    if falls || next.scheme.is_ftp() {
                        return Err(no_data());
                    }
                    (url, places) = (next, &[]);
                }
                status => {
                    con.verbose(format_args!("{host}: the answer was {status}"));
                    return Err(no_data());
                }
            }
        }
        Err(no_data())
    }
    fn once(
        &self,
        url: &Url,
        body: Option<&[u8]>,
        places: &[(Vec<u8>, u16)],
    ) -> io::Result<Answer> {
        let secure = url.scheme == Scheme::Https;
        let end = Instant::now() + LONGEST;
        let stream = Until {
            stream: self.connected(url, places)?,
            end,
            pause: Duration::from_secs(60),
        };
        let mut stream: Box<dyn Talk> = match secure {
            false => Box::new(stream),
            true => self.secured(stream, &url.host, &[b"http/1.1"])?,
        };
        let (target, login) = match &self.through {
            Through::Proxy(proxy) if !secure => {
                let whole = [b"http://", &url.authority[..], &url.target].concat();
                (whole, proxy.login.as_deref())
            }
            _ => (url.target.clone(), None),
        };
        let verb: &[u8] = if body.is_some() { b"POST" } else { b"GET" };
        let mut request = Request::new(verb, &url.authority, &target)?;
        request.remove(b"User-Agent");
        request.set(b"Connection", b"close")?;
        if body.is_none() {
            request.set(b"Cache-Control", b"no-cache")?;
        }
        if let Some(own) = login {
            request.set(
                b"Proxy-Authorization",
                &basic_field(&bu_http::url::decode(own)),
            )?;
        }
        if let Some(own) = &url.login {
            request.set(b"Authorization", &basic_field(&bu_http::url::decode(own)))?;
        }
        request.send(&mut stream, body)?;
        let mut input = BufReader::new(stream);
        let reply = Response::read(&mut input, false, io::sink())?;
        let mut own = Answer {
            status: reply.status,
            moved: reply.header(b"Location").map(<[u8]>::to_vec),
            body: Vec::new(),
        };
        if own.status > 299 {
            return Ok(own);
        }
        reply
            .body(input)
            .take(MOST + 1)
            .read_to_end(&mut own.body)?;
        match own.body.len() as u64 > MOST {
            true => Err(Failure::new("Too large", NET + 67).into()),
            false => Ok(own),
        }
    }
    /// A way to a server, over whoever stands between.
    fn connected(&self, url: &Url, places: &[(Vec<u8>, u16)]) -> io::Result<TcpStream> {
        let own = (url.host.clone(), url.port);
        let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
        for (host, port) in places.iter().chain([&own]) {
            match self.connect(url, host, *port) {
                Ok(own) => return Ok(own),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
    /// A connection with nobody between.
    fn to(&self, host: &[u8], port: u16) -> io::Result<TcpStream> {
        let places = bu_inet::endpoints_of(host, port, self.family);
        let places = places.map_err(|e| io::Error::new(io::ErrorKind::NotFound, e))?;
        bu_inet::race(&places, bu_inet::HEAD_START, Some(self.limit))
    }
    fn connect(&self, url: &Url, host: &[u8], port: u16) -> io::Result<TcpStream> {
        match &self.through {
            Through::Nobody => self.to(host, port),
            Through::Tor(own) => {
                let mut stream = self.to(b"127.0.0.1", *own)?;
                let place = match bu_inet::parse_ip(host) {
                    Some(own) => socks::Place::Address(SocketAddr::new(own, port)),
                    None => socks::Place::Name(host, port),
                };
                // Tor may take as long as it wants for its way.
                stream.set_read_timeout(Some(Duration::from_secs(60)))?;
                // Those with another login get another way through Tor, so that nobody can tell that
                // two questions are of the same person.
                let who = shown(&url.host);
                socks::five(&mut stream, place, Some((who.as_bytes(), b"0")))?;
                Ok(stream)
            }
            Through::Proxy(proxy) => {
                let mut stream = self.to(&proxy.host, proxy.port)?;
                if url.scheme != Scheme::Https {
                    return Ok(stream);
                }
                let name = match host.contains(&b':') {
                    true => format!("[{}]:{port}", shown(host)),
                    false => format!("{}:{port}", shown(host)),
                };
                let mut request = Request::new(b"CONNECT", name.as_bytes(), name.as_bytes())?;
                for own in [&b"User-Agent"[..], b"Accept", b"Accept-Encoding"] {
                    request.remove(own);
                }
                if let Some(own) = &proxy.login {
                    let own = basic_field(&bu_http::url::decode(own));
                    request.set(b"Proxy-Authorization", &own)?;
                }
                request.send(&mut stream, None)?;
                // Byte by byte: what follows is for whoever is behind the proxy.
                let mut input = BufReader::with_capacity(1, &mut stream);
                let reply = Response::read(&mut input, true, io::sink())?;
                match reply.status {
                    200..=299 => Ok(stream),
                    _ => Err(io::ErrorKind::ConnectionRefused.into()),
                }
            }
        }
    }
}
/// The order, the weight, the port, and the name in an SRV record.
fn place(raw: &[u8]) -> Option<(u16, u16, u16, Vec<u8>)> {
    let two = |at: usize| Some(u16::from_be_bytes([*raw.get(at)?, *raw.get(at + 1)?]));
    let (order, weight, port) = (two(0)?, two(2)?, two(4)?);
    let mut name = Vec::new();
    let mut rest = &raw[6..];
    loop {
        let (size, own) = rest.split_first()?;
        if *size == 0 {
            break;
        }
        let (label, own) = own.split_at_checked(usize::from(*size))?;
        if !label
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(b))
        {
            return None;
        }
        if !name.is_empty() {
            name.push(b'.');
        }
        name.extend(label);
        rest = own;
    }
    // Only a dot says that there is no such service.
    (!name.is_empty() && port != 0).then_some((order, weight, port, name))
}
fn failure(e: io::Error) -> Failure {
    match e.kind() {
        io::ErrorKind::NotFound => no_host(),
        io::ErrorKind::ConnectionRefused => Failure::new("Connection refused", SYSTEM + 25),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            Failure::new("Connection timed out", SYSTEM + 138)
        }
        _ => e.into(),
    }
}

#[test]
fn the_name_of_a_server_says_how_it_is_asked() {
    let of = |name: &str| match Web::read(name) {
        Ok(own) => shown(&own.url(b"").authority),
        Err(e) => e.text,
    };
    for (name, want) in [
        (
            "keys.example.org",
            "keys.example.org:11371",
        ),
        (
            "hkps:keys.example.org",
            "keys.example.org",
        ),
        (
            "HKPS://Keys.Example.org/a?b",
            "keys.example.org",
        ),
        (
            "hkp://keys.example.org:80",
            "keys.example.org",
        ),
        (
            "https://keys.example.org",
            "keys.example.org",
        ),
        ("hkp://[::1]", "[::1]:11371"),
        ("hkp://[::1]:8000", "[::1]:8000"),
        ("hkp://a b", "Syntax error in URI"),
        ("hkp://", "Unknown host"),
        ("ftp://keys.example.org", "No keyserver available"),
    ] {
        assert_eq!(of(name), want, "{name}");
    }
}
#[test]
fn a_person_has_a_name_in_the_directory() {
    // The example of the draft, section 3.1.
    let own = Mail::read(b"joe.doe@example.org").unwrap();
    assert_eq!(own.directory_name(), "iy9q119eutrkn8s1mk4r39qejnbu3n5q");
}
#[test]
fn damaged_records_say_nothing_wrong() {
    let srv = b"\0\x01\0\x02\x2c\x6b\x04keys\x07example\x03org\0";
    let named = place(srv).unwrap();
    assert_eq!((named.2, &named.3[..]), (11371, &b"keys.example.org"[..]));
    assert_eq!(place(b"\0\x01\0\x02\x2c\x6b\0"), None);
    let own = b"\0\x06\0\0\0\x02abhttps://example.org/key";
    let want = Cert::Elsewhere(b"ab".to_vec(), b"https://example.org/key".to_vec());
    assert_eq!(cert(own), Some(want));
    for raw in [&srv[..], own] {
        for cut in 0..raw.len() {
            assert!(place(&raw[..cut]).is_none_or(|own| raw != srv || own.3.len() < 16));
            cert(&raw[..cut]);
            for b in [0, 1, 63, 255] {
                let mut odd = raw.to_vec();
                odd[cut] = b;
                (place(&odd), cert(&odd));
            }
        }
    }
}
