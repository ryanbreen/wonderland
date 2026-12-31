//! `openssl s_client`: a client of TLS that shows what a server says about itself.
//!
//! It never shows the secrets of a session, nor its tickets. -sess_out writes them to a file.
use super::{
    args::{Any, Args, Asked, Flag, Form, Missing, Number, Rest, Row, SOURCES},
    fail, fault,
    files::Out,
    keys, make,
    session::Record,
    text,
    tls::{self, Terms},
    trust::{self, Trust},
    Fault, Result,
};
use bu_inet::Family;
use bu_sys::terminal::{poll_any, poll_inputs};
use bu_tls::{
    names, printable,
    x509::{self, Purpose, View},
    Client, Fault as Refusal, Reason, Session, Settings, Trust as Trusts, Version, Watch,
};
use std::{
    cell::{Cell, RefCell},
    io::{self, ErrorKind, Read, Write},
    net::{SocketAddr, TcpStream},
    os::fd::AsFd,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

const OPTIONS: &[Row] = &[
    (
        "connect",
        Any("HOST:PORT"),
        "the server, which is localhost:4433 without this",
    ),
    ("host", Any("HOST"), "the server"),
    ("port", Number, "its port"),
    ("4", Flag, "only IPv4"),
    ("6", Flag, "only IPv6"),
    (
        "servername",
        Any("NAME"),
        "the name that the server is asked for",
    ),
    ("noservername", Flag, "do not tell the server a name"),
    (
        "starttls",
        Any("PROTOCOL"),
        "ask for TLS first: smtp, lmtp, pop3, imap, or ftp",
    ),
    (
        "name",
        Any("HOST"),
        "this host's name for -starttls with smtp and lmtp",
    ),
    (
        "showcerts",
        Flag,
        "show all certificates of the server, and not only the first",
    ),
    ("brief", Flag, "sum the connection up in a few lines"),
    (
        "quiet",
        Flag,
        "show only what the server sends, and stay until it ends",
    ),
    (
        "verify",
        Number,
        "how many authorities may stand between the two ends",
    ),
    (
        "verify_return_error",
        Flag,
        "end when something is wrong with the certificate",
    ),
    ("verify_quiet", Flag, "tell only what is wrong"),
    ("nameopt", Any("LIST"), "how names are shown"),
    ("cert", Any("FILE"), "the certificate of this side"),
    ("certform", Form, "its format"),
    (
        "cert_chain",
        Any("FILE"),
        "the certificates that lead to its issuer",
    ),
    (
        "key",
        Any("FILE"),
        "its private key, which can be in the file of -cert",
    ),
    ("keyform", Form, "the format of the key"),
    ("pass", Any("SOURCE"), "where the password of the key is"),
    ("CRL", Any("FILE"), "a list of revoked certificates"),
    (
        "alpn",
        Any("LIST"),
        "the protocols to offer, such as h2,http/1.1",
    ),
    ("crlf", Flag, "send each line with CR and LF at its end"),
    ("ign_eof", Flag, "go on when the input ends"),
    ("no_ign_eof", Flag, "end with the input, also with -quiet"),
    (
        "nocommands",
        Flag,
        "send lines that begin with Q or another command too",
    ),
    (
        "ignore_unexpected_eof",
        Flag,
        "take a connection that ends without a word as closed",
    ),
    (
        "sess_out",
        Any("FILE"),
        "write the session, with its secret, to this file",
    ),
    (
        "sess_in",
        Any("FILE"),
        "go on with the session of this file, if the server does",
    ),
    (
        "reconnect",
        Flag,
        "connect five more times, and go on with the session",
    ),
    ("CRLform", Missing, ""),
    ("adv", Missing, ""),
    ("bind", Missing, ""),
    ("crl_download", Missing, ""),
    ("ct", Missing, ""),
    ("dane_ee_no_namechecks", Missing, ""),
    ("dane_tlsa_domain", Missing, ""),
    ("dane_tlsa_rrdata", Missing, ""),
    ("enable_pha", Missing, ""),
    ("fallback_scsv", Missing, ""),
    ("maxfraglen", Missing, ""),
    ("no-interactive", Missing, ""),
    ("noct", Missing, ""),
    ("prexit", Missing, ""),
    ("proxy", Missing, ""),
    ("proxy_pass", Missing, ""),
    ("proxy_user", Missing, ""),
    ("quic", Missing, ""),
    ("requestCAfile", Missing, ""),
    ("srp_lateuser", Missing, ""),
    ("srp_moregroups", Missing, ""),
    ("srp_strength", Missing, ""),
    ("srppass", Missing, ""),
    ("srpuser", Missing, ""),
    ("ssl_client_engine", Missing, ""),
    ("xmpphost", Missing, ""),
];

/// A connection that counts its bytes. Once it does not block, what the other side does not take
/// yet waits here, so that this side can go on reading.
struct Wire {
    stream: TcpStream,
    read: Rc<Cell<u64>>,
    written: Rc<Cell<u64>>,
    waiting: Vec<u8>,
    blocks: bool,
}
impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let size = self.stream.read(buffer)?;
        self.read.set(self.read.get() + size as u64);
        Ok(size)
    }
}
impl Write for Wire {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.written.set(self.written.get() + data.len() as u64);
        if self.blocks {
            self.stream.write_all(data)?;
        } else {
            self.waiting.extend(data);
            self.pump()?;
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Wire {
    fn pump(&mut self) -> io::Result<()> {
        let mut at = 0;
        let ended = loop {
            if at == self.waiting.len() {
                break Ok(());
            }
            match self.stream.write(&self.waiting[at..]) {
                Ok(size) => at += size,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break Ok(()),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        self.waiting.drain(..at);
        ended
    }
}

/// The host and the port of -connect and the like. A host that is an address can be in brackets.
pub fn target(text: &str) -> Option<(String, String)> {
    if let Some(rest) = text.strip_prefix('[') {
        let (host, rest) = rest.split_once(']')?;
        let port = match rest {
            "" => "",
            own => own.strip_prefix(':')?,
        };
        return Some((host.into(), port.into()));
    }
    match text.matches(':').count() {
        0 => Some((text.into(), String::new())),
        1 => text.split_once(':').map(|own| (own.0.into(), own.1.into())),
        // The original cannot tell the port of one without brackets either.
        _ => None,
    }
}
/// A port by its number, or by the name of a service in /etc/services.
pub fn port(text: &str) -> Option<u16> {
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().ok();
    }
    let services = bu_inet::config("/etc/services").unwrap_or_default();
    let services = String::from_utf8_lossy(&services).into_owned();
    let mut rows = services
        .lines()
        .map(|row| row.split('#').next().unwrap_or(""));
    rows.find_map(|row| {
        let mut words = row.split_whitespace();
        let (name, number) = (words.next()?, words.next()?.strip_suffix("/tcp")?);
        (name == text || words.any(|own| own == text)).then(|| number.parse().ok())?
    })
}
/// Whether a host has the form of a name in the DNS, which is when the server gets to know it.
fn is_name(host: &str) -> bool {
    let labels = || host.trim_end_matches('.').split('.');
    let good = |own: &str| {
        let hyphens = own.starts_with('-') || own.ends_with('-');
        !own.is_empty()
            && !hyphens
            && own
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    labels().count() > 1 && labels().all(good) && host.parse::<std::net::IpAddr>().is_err()
}

pub fn addresses(name: &str, host: &str, number: u16, family: Family) -> Result<Vec<SocketAddr>> {
    let found = bu_inet::endpoints_of(host.as_bytes(), number, family);
    let mut found =
        found.map_err(|e| fault(format!("{name}: {host}: {}", bu_inet::lookup_reason(&e))))?;
    if found.iter().all(|own| own.ip().is_loopback()) {
        found.sort_by_key(SocketAddr::is_ipv4);
    }
    Ok(found)
}
fn connected(own: &Args, host: &str, number: u16) -> Result<TcpStream> {
    let family = match (own.has("4"), own.has("6")) {
        (true, _) => Family::V4,
        (_, true) => Family::V6,
        _ => Family::Any,
    };
    let mut last = None;
    for address in addresses("s_client", host, number, family)? {
        match TcpStream::connect(address) {
            Ok(stream) => {
                bu_sys::eprintln!("Connecting to {}", address.ip());
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) => last = Some(e),
        }
    }
    let number = last
        .as_ref()
        .and_then(io::Error::raw_os_error)
        .unwrap_or_default();
    let why = last.map_or("no address".into(), |e| bu_diag::file_error(&e));
    bu_sys::eprintln!("connect:errno={number}");
    fail(format!("s_client: {host}: {why}"))
}

/// The most that a server may say before TLS begins.
const GREETING: usize = 1 << 16;
/// A line of a server that does not speak TLS yet, one byte at a time, as TLS follows.
fn line(stream: &mut TcpStream, room: &mut usize) -> io::Result<Vec<u8>> {
    let mut own = Vec::new();
    let mut byte = [0];
    while own.last() != Some(&b'\n') {
        if *room == 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "the greeting is too long",
            ));
        }
        if stream.read(&mut byte)? == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        *room -= 1;
        own.push(byte[0]);
    }
    Ok(own)
}
const PROTOCOLS: [&str; 5] = ["smtp", "lmtp", "pop3", "imap", "ftp"];
/// Ask a server of another protocol to go on with TLS: RFC 3207 for SMTP, RFC 2595 for IMAP and
/// POP3, and RFC 4217 for FTP. The last line that it said ahead of that comes back.
fn upgrade(stream: &mut TcpStream, protocol: &str, name: &str) -> io::Result<Vec<u8>> {
    let mut room = GREETING;
    // A reply of several lines has a hyphen behind its number on all but the last one.
    let mut reply = |stream: &mut TcpStream| -> io::Result<(Vec<u8>, bool)> {
        let mut can = false;
        loop {
            let own = line(stream, &mut room)?;
            let word = own.to_ascii_uppercase();
            can |= word.windows(8).any(|part| part == b"STARTTLS");
            let more = match protocol {
                "imap" => own.starts_with(b"* ") && word.starts_with(b"* CAPABILITY"),
                "pop3" => false,
                _ => !(own.len() > 3 && own[..3].iter().all(u8::is_ascii_digit) && own[3] != b'-'),
            };
            if !more {
                return Ok((own, can));
            }
        }
    };
    let (mut last, _) = reply(stream)?;
    let hello = match protocol {
        "smtp" => format!("EHLO {name}\r\n"),
        "lmtp" => format!("LHLO {name}\r\n"),
        "imap" => ". CAPABILITY\r\n".into(),
        _ => String::new(),
    };
    if !hello.is_empty() {
        stream.write_all(hello.as_bytes())?;
        let own = reply(stream)?;
        last = own.0;
        if !own.1 {
            bu_sys::eprintln!("Didn't find STARTTLS in server response, trying anyway...");
        }
    }
    stream.write_all(match protocol {
        "imap" => b". STARTTLS\r\n",
        "ftp" => b"AUTH TLS\r\n",
        "pop3" => b"STLS\r\n",
        _ => b"STARTTLS\r\n",
    })?;
    reply(stream)?;
    Ok(last)
}

pub fn main(args: &[std::ffi::OsString]) -> Result<()> {
    let tables = &[OPTIONS, tls::OPTIONS, trust::STORES, trust::LOOKS, SOURCES];
    let own = match Args::read("s_client", tables, Rest::None, 1, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Connect to a server with TLS, show its certificates and what was agreed \
                         on, and pass data on.\nA line that begins with Q ends the connection.";
            return super::help("s_client [OPTION]... [HOST:PORT]", about, tables);
        }
    };
    if own.has("servername") && own.has("noservername") {
        return Err(own.wrong("Can't use -servername and -noservername together"));
    }
    let given = own.text("connect");
    let rest = own.rest.first().map(|own| own.to_string_lossy());
    if given.is_some() && rest.is_some() {
        return Err(own.wrong("cannot provide both -connect option and target parameter"));
    }
    let mut to = (String::new(), String::new());
    if let Some(text) = given.or(rest) {
        to = target(&text).ok_or_else(|| {
            let what = "-connect argument or target parameter malformed or ambiguous";
            fault(format!("s_client: {what}"))
        })?;
    }
    if let Some(host) = own.text("host") {
        to.0 = host.into();
    }
    if let Some(number) = own.text("port") {
        to.1 = number.into();
    }
    let host = if to.0.is_empty() {
        "localhost".to_string()
    } else {
        to.0
    };
    let number = match &to.1[..] {
        "" => 4433,
        text => port(text)
            .ok_or_else(|| fault(format!("s_client: {text} is no port and no service")))?,
    };
    let protocol = own.text("starttls");
    if let Some(word) = protocol.as_deref().filter(|own| !PROTOCOLS.contains(own)) {
        let known = PROTOCOLS.join("\n\t");
        let text =
            format!("s_client: {word} is not built\ns_client: Value must be one of:\n\t{known}");
        return fail(text);
    }
    let look = trust::look(&own)?;
    let terms = Terms::read(&own)?;
    let protocols = tls::protocols(&own)?;
    let identity = tls::identity(
        &own,
        "client",
        ["cert", "key", "cert_chain"].map(|o| own.value(o)),
    )?;
    let lists = own.all("CRL");
    let mut trust = Trust::read(&own, &[], &[], &lists)?;
    trust.purpose.get_or_insert(Purpose::Server);
    if !own.has("auth_level") {
        trust.level = usize::from(terms.level);
    }
    if let Some(depth) = own.number("verify") {
        trust.depth = usize::try_from(depth).ok();
        bu_sys::eprintln!("verify depth is {depth}");
    }

    let brief = own.has("brief");
    let quiet = own.has("quiet");
    let broken = |e: io::Error| fault(format!("s_client: {}", why(&e)));
    let mut session = None;
    if let Some(path) = own.value("sess_in") {
        let record = Record::load(Some(path), None);
        let record = record.map_err(|own| {
            let path = path.to_string_lossy();
            fault(format!(
                "s_client: Can't open session file {path}\n{}",
                own.text
            ))
        })?;
        session = record.session();
        if session.is_none() {
            bu_sys::eprintln!("s_client: The session of the file is of no use here");
        }
    }
    let name = match own.text("servername") {
        Some(own) => Some(own.into_owned()),
        None => is_name(&host).then(|| host.clone()),
    };
    let unnamed = name.is_none() && !own.has("noservername");
    let name = name.filter(|_| !own.has("noservername"));

    let talk = tls::Talk {
        look,
        quiet: brief || own.has("verify_quiet"),
        stops: own.has("verify_return_error"),
    };
    let seen = Seen {
        trust: RefCell::new(trust),
        chain: RefCell::default(),
        code: Cell::new(0),
        talk,
        unnamed,
    };
    let examine = |chain: &[Vec<u8>]| seen.examine(chain);
    let list: Vec<&[u8]> = protocols.iter().map(Vec::as_slice).collect();
    let kept = Arc::new(Kept::default());
    let watch: Arc<dyn Watch> = kept.clone();
    let settings = Settings {
        trust: Trusts::Shown(&examine),
        protocols: &list,
        identity: identity.as_ref(),
        oldest: terms.oldest(),
        newest: terms.newest(),
        suites: &terms.suites,
        groups: &terms.groups,
        shares: &terms.shares,
        schemes: &terms.schemes,
        short: terms.level < 2,
        silent: name.is_none(),
        unnamed: true,
        tickets: !own.has("no_ticket"),
        watch: Some(&watch),
        ..Settings::default()
    };
    let mut out = Out::standard();
    let mut rounds = if own.has("reconnect") { 5 } else { 0 };
    let mut first = true;
    loop {
        let mut stream = connected(&own, &host, number)?;
        let mut greeting = None;
        if let Some(protocol) = &protocol {
            let name = own.text("name").unwrap_or("mail.example.com".into());
            greeting = Some(upgrade(&mut stream, protocol, &name).map_err(broken)?);
        }
        let (read, written) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let wire = Wire {
            stream,
            read: Rc::clone(&read),
            written: Rc::clone(&written),
            waiting: Vec::new(),
            blocks: true,
        };
        let wanted = name.as_deref().unwrap_or(&host);
        let settings = Settings {
            session: session.as_ref().map(|own| &own.0),
            ..settings
        };
        let client = Client::connect(wire, wanted.as_bytes(), &settings);
        let report = Report {
            own: &own,
            seen: &seen,
            moved: (read.get(), written.get()),
            schemes: &terms.schemes,
        };
        let client = match client {
            Ok(client) => client,
            Err(e) => {
                if !brief && !quiet {
                    report.long(&mut out, None);
                }
                out.close()?;
                return Err(broken(e));
            }
        };
        if let Some((_, code)) = session.as_ref().filter(|_| client.resumed()) {
            seen.resume(*code, &client)?;
        }
        if brief {
            report.brief(&client);
        } else if !quiet && first {
            report.long(&mut out, Some(&client));
        } else if !quiet {
            out.line("drop connection and then reconnect\nCONNECTED(00000003)");
            report.agreement(&mut out, &client, false);
        }
        out.finished()?;
        if let Some(last) = greeting {
            let shown = printable(last.trim_ascii_end());
            bu_sys::eprintln!("{}", String::from_utf8_lossy(&shown));
        }
        let code = seen.code.get();
        if let Some(own) = client.session() {
            kept.session(own.clone());
        }
        kept.save(&own, code)?;
        if rounds == 0 {
            return talk_on(&own, client, out, (&kept, code));
        }
        rounds -= 1;
        first = false;
        if let Some(own) = kept.last() {
            session = Some((own, code));
        }
    }
}

/// The last session that the server lets this client go on with, and whether no file has it yet.
#[derive(Default)]
struct Kept(Mutex<(Option<Session>, bool)>);
impl Watch for Kept {
    fn session(&self, session: Session) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = (Some(session), true);
    }
}
impl Kept {
    fn last(&self) -> Option<Session> {
        let own = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        own.0.clone()
    }
    /// Write a new one to the file of -sess_out.
    fn save(&self, own: &Args, code: u8) -> Result<()> {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let is_new = std::mem::take(&mut kept.1);
        match (own.value("sess_out"), &kept.0) {
            (Some(path), Some(session)) if is_new => Record::new(session, code).save(path),
            _ => Ok(()),
        }
    }
}

/// Why it did not work, in words.
pub fn why(e: &io::Error) -> String {
    match Refusal::of(e) {
        Some(Refusal::Untrusted(Reason::Path(_))) => "the certificate was refused".into(),
        Some(own) => own.to_string(),
        None if e.kind() == ErrorKind::UnexpectedEof => "the server ended the connection".into(),
        None if e.raw_os_error().is_some() => bu_diag::file_error(e),
        None => e.to_string(),
    }
}

/// What a look at the certificates of the server found.
struct Seen {
    trust: RefCell<Trust>,
    chain: RefCell<Vec<Vec<u8>>>,
    code: Cell<u8>,
    talk: tls::Talk,
    /// Whether the server does not know which name is meant.
    unnamed: bool,
}
impl Seen {
    fn examine(&self, chain: &[Vec<u8>]) -> io::Result<()> {
        if self.unnamed {
            bu_sys::eprintln!("Can't use SSL_get_servername");
        }
        *self.chain.borrow_mut() = chain.to_vec();
        let mut trust = self.trust.borrow_mut();
        trust.others = chain.iter().skip(1).cloned().collect();
        let answer = chain.first().and_then(|own| trust.examine(own));
        let answer = answer.ok_or(Refusal::Untrusted(Reason::Form))?;
        self.code.set(tls::tell(&answer, self.talk));
        match self.code.get() {
            code if code != 0 && self.talk.stops => {
                Err(Refusal::Untrusted(Reason::Path(code)).into())
            }
            _ => Ok(()),
        }
    }
    /// Take what an earlier connection found, as the server shows no certificate now.
    fn resume(&self, code: u8, client: &Client<Wire>) -> Result<()> {
        if self.unnamed {
            bu_sys::eprintln!("Can't use SSL_get_servername");
        }
        self.code.set(code);
        *self.chain.borrow_mut() = client.certificates().to_vec();
        match code != 0 && self.talk.stops {
            true => fail(format!(
                "s_client: the certificate was refused: {}",
                x509::explain(code)
            )),
            false => Ok(()),
        }
    }
}

struct Report<'a> {
    own: &'a Args,
    seen: &'a Seen,
    /// The bytes of the handshake that came and went.
    moved: (u64, u64),
    /// Those of the options, or none for all.
    schemes: &'a [u16],
}
impl Report<'_> {
    fn verification(&self) -> String {
        match self.seen.code.get() {
            0 => {
                let host = self
                    .own
                    .text("verify_hostname")
                    .or(self.own.text("verify_ip"));
                let host = host.map(|own| format!("\nVerified peername: {own}"));
                format!("Verification: OK{}", host.unwrap_or_default())
            }
            code => format!("Verification error: {}", x509::explain(code)),
        }
    }
    /// The lines about what a server asks for, and how it signed.
    fn asked(&self, client: &Client<Wire>, both: bool) -> Vec<String> {
        let mut out = Vec::new();
        let Some(asked) = client.asked().filter(|own| !own.schemes.is_empty()) else {
            return out;
        };
        let theirs = tls::codes(&asked.schemes);
        out.push(format!(
            "Requested Signature Algorithms: {}",
            tls::schemes(theirs.clone())
        ));
        if both {
            let ours = match self.schemes {
                [] => names::usual_schemes(),
                own => own,
            };
            let shared = tls::schemes(theirs.filter(|own| ours.contains(own)));
            out.push(format!("Shared Requested Signature Algorithms: {shared}"));
        }
        out
    }
    fn brief(&self, client: &Client<Wire>) {
        let mut out = vec![
            "CONNECTION ESTABLISHED".to_string(),
            format!("Protocol version: {}", tls::version(client.version())),
            format!("Ciphersuite: {}", client.agreed().0),
        ];
        out.extend(self.asked(client, false));
        let look = self.seen.talk.look;
        if let Some(raw) = client.certificates().first() {
            let name = trust::holder(raw, look);
            out.push(format!(
                "Peer certificate: {}",
                String::from_utf8_lossy(&name)
            ));
            let (scheme, _) = client.numbers();
            if let Some(scheme) = scheme {
                let (hash, name) = tls::signature(scheme);
                out.extend(hash.map(|own| format!("Hash used: {own}")));
                out.push(format!("Signature type: {name}"));
            }
            out.push(self.verification());
        } else {
            out.push("No peer certificate or raw public key".into());
        }
        out.extend(exchange(client));
        bu_sys::eprintln!("{}", out.join("\n"));
    }
    fn long(&self, out: &mut Out, client: Option<&Client<Wire>>) {
        let look = self.seen.talk.look;
        let shows = self.own.has("showcerts");
        // The descriptor is that of this process, which means nothing to a reader.
        out.line("CONNECTED(00000003)\n---");
        let chain = self.seen.chain.borrow();
        let resumed = client.is_some_and(|own| own.resumed());
        if !chain.is_empty() && !resumed {
            out.line("Certificate chain");
            for (at, raw) in chain.iter().enumerate() {
                let Some(own) = View::read(raw) else {
                    out.line(format!("{at:2} s:(unknown)"));
                    continue;
                };
                out.line(look.titled(&format!("{at:2} s:"), own.subject, 0));
                out.line(look.titled("   i:", own.issuer, 0));
                let mut signed = own.signed.algorithm;
                let signed = signed.oid().map(x509::long).unwrap_or_default();
                out.line(format!(
                    "   a:PKEY: {}; sigalg: {signed}",
                    tls::key(own.info).0
                ));
                let [start, end] = [own.start, own.end].map(|own| text::time(own, false));
                out.line(format!("   v:NotBefore: {start}; NotAfter: {end}"));
                if shows {
                    keys::put(out, false, "CERTIFICATE", raw);
                }
            }
            out.line("---");
        }
        match chain.first().filter(|_| client.is_some()) {
            Some(raw) => {
                out.line("Server certificate");
                if !shows || resumed {
                    keys::put(out, false, "CERTIFICATE", raw);
                }
                if let Some(own) = View::read(raw) {
                    out.line(look.titled("subject=", own.subject, 0));
                    out.line(look.titled("issuer=", own.issuer, 0));
                }
            }
            None => out.line("no peer certificate available"),
        }
        out.line("---");
        let asked = client.and_then(|own| own.asked());
        match asked.filter(|own| !own.names.is_empty()) {
            Some(own) => {
                out.line("Acceptable client certificate CA names");
                own.names
                    .iter()
                    .for_each(|name| out.line(look.show(name, 0)));
            }
            None => out.line("No client certificate CA names sent"),
        }
        if let Some(client) = client {
            if let Some(own) = asked.filter(|own| !own.kinds.is_empty()) {
                out.line(format!("Client Certificate Types: {}", kinds(&own.kinds)));
            }
            self.asked(client, true)
                .iter()
                .for_each(|own| out.line(own));
            if let Some(scheme) = client.numbers().0 {
                let (hash, name) = tls::signature(scheme);
                if let Some(hash) = hash {
                    out.line(format!("Peer signing digest: {hash}"));
                }
                out.line(format!("Peer signature type: {name}"));
            }
            if let Some(own) = exchange(client) {
                out.line(own);
            }
        }
        out.line("---");
        let (read, written) = self.moved;
        out.line(format!(
            "SSL handshake has read {read} bytes and written {written} bytes"
        ));
        let Some(client) = client else {
            out.line(self.verification());
            out.line("---");
            out.line("New, (NONE), Cipher is (NONE)");
            out.line("No ALPN negotiated");
            out.line(self.code("Verify return code"));
            out.line("---");
            return;
        };
        self.agreement(out, client, true);
    }
    /// What the two sides agreed on, `whole` with the key of the certificate.
    fn agreement(&self, out: &mut Out, client: &Client<Wire>, whole: bool) {
        out.line(self.verification());
        out.line("---");
        let (version, suite) = (client.version(), client.agreed().0);
        let modern = version == Version::Tls13;
        let shown = tls::version(version);
        // This is the first version that has the suite, and the next line that of the connection.
        let id = names::SUITES
            .iter()
            .find(|row| row.0 == suite)
            .map_or(0, |row| row.2);
        let first = names::about(id).map_or(shown, |own| own.version);
        out.line(format!(
            "{}, {first}, Cipher is {suite}\nProtocol: {shown}",
            if client.resumed() { "Reused" } else { "New" }
        ));
        if whole {
            let bits = tls::key(&client.public_key()).1;
            out.line(format!("Server public key is {bits} bit"));
        }
        out.line(match modern {
            true => "This TLS version forbids renegotiation.",
            false => "Secure Renegotiation IS supported",
        });
        out.line("Compression: NONE\nExpansion: NONE");
        match client.protocol() {
            Some(own) => {
                out.add("ALPN protocol: ");
                out.line(printable(own));
            }
            None => out.line("No ALPN negotiated"),
        }
        if modern {
            out.line("Early data was not sent");
            out.line(self.code("Verify return code"));
        } else {
            let (id, extended) = client.number();
            out.line(format!(
                "SSL-Session:\n    Protocol  : {shown}\n    Cipher    : {suite}"
            ));
            out.line(format!("    Session-ID: {}", text::capitals(id, "")));
            let age = client.session().map_or(0, |own| own.saved().age.as_secs());
            let start = make::now().saturating_sub_unsigned(age);
            out.line(format!("    Start Time: {start}"));
            out.line(self.code("    Verify return code"));
            let extended = if extended { "yes" } else { "no" };
            out.line(format!("    Extended master secret: {extended}"));
        }
        out.line("---");
    }
    fn code(&self, title: &str) -> String {
        let code = self.seen.code.get();
        format!("{title}: {code} ({})", tls::verdict(code))
    }
}
/// The line about the key exchange. A session of TLS 1.2 that goes on has none.
fn exchange(client: &Client<Wire>) -> Option<String> {
    let is_new = !client.resumed() || client.version() == Version::Tls13;
    let own = tls::exchange(client.numbers().1, client.field());
    own.filter(|_| is_new)
}
/// The kinds of certificates by their numbers in RFC 5246 section 7.4.4 and RFC 8422 section 5.5.
fn kinds(list: &[u8]) -> String {
    let name = |own: &u8| match own {
        1 => "RSA sign".into(),
        2 => "DSA sign".into(),
        3 => "RSA fixed DH".into(),
        4 => "DSS fixed DH".into(),
        64 => "ECDSA sign".into(),
        65 => "RSA fixed ECDH".into(),
        66 => "ECDSA fixed ECDH".into(),
        own => format!("UNKNOWN ({own}),"),
    };
    let all: Vec<String> = list.iter().map(name).collect();
    all.join(", ")
}

/// The most that waits for a server that does not read, before this side stops reading its input.
const ROOM: usize = 1 << 16;
/// Pass on what comes from both sides until one of them ends.
fn talk_on(
    own: &Args,
    mut client: Client<Wire>,
    mut out: Out,
    (kept, code): (&Kept, u8),
) -> Result<()> {
    let stays = (own.has("quiet") || own.has("ign_eof")) && !own.has("no_ign_eof");
    let commands = !(own.has("quiet") || own.has("ign_eof") || own.has("nocommands"));
    let modern = client.version() == Version::Tls13;
    let lost = |e: io::Error| fault(format!("s_client: {}", why(&e)));
    client.get_mut().blocks = false;
    client
        .get_ref()
        .stream
        .set_nonblocking(true)
        .map_err(lost)?;
    let mut input = Some(bu_sys::stdin().map_err(lost)?);
    let mut buffer = vec![0; 1 << 14];
    loop {
        // Whatever is there of the server goes first.
        loop {
            let read = client.read(&mut buffer);
            // A ticket can come at any time.
            kept.save(own, code)?;
            match read {
                Ok(0) => {
                    if !own.has("brief") && !own.has("quiet") {
                        out.line("closed");
                    }
                    return out.close();
                }
                Ok(size) => out.foreign(&buffer[..size])?,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => {
                    out.finished()?;
                    return match Refusal::of(&e) {
                        Some(Refusal::Cut) if own.has("ignore_unexpected_eof") => Ok(()),
                        None if e.raw_os_error().is_some() => Err(reset(own, &e)),
                        _ => Err(lost(e)),
                    };
                }
            }
        }
        out.finished()?;
        let wire = client.get_mut();
        wire.pump().map_err(lost)?;
        let waits = !wire.waiting.is_empty();
        let socket = wire.stream.as_fd();
        let Some(from) = input.as_ref().filter(|_| wire.waiting.len() < ROOM) else {
            let writers = if waits { vec![socket] } else { Vec::new() };
            poll_any(&[socket], &writers, -1).map_err(lost)?;
            continue;
        };
        // While something waits to go out, look at it again soon.
        let ready = poll_inputs(&[socket, from.as_fd()], if waits { 10 } else { -1 });
        let ready = match ready {
            Ok(own) => own,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(lost(e)),
        };
        if !ready.get(1).copied().unwrap_or_default() {
            continue;
        }
        let size = match input.as_mut().map(|own| own.read(&mut buffer)) {
            Some(Ok(size)) => size,
            Some(Err(e)) if e.kind() == ErrorKind::Interrupted => continue,
            _ => 0,
        };
        let data = &buffer[..size];
        if size == 0 && stays {
            input = None;
            continue;
        }
        if size == 0 || commands && data[0] == b'Q' {
            bu_sys::eprintln!("DONE");
            return farewell(own, client);
        }
        let command = match data[0] {
            b'C' => true,
            b'R' => !modern,
            b'k' | b'K' => modern,
            _ => false,
        };
        if commands && command {
            let letter = char::from(data[0]);
            bu_sys::eprintln!(
                "s_client: The command {letter} is not built; -nocommands sends such lines"
            );
            continue;
        }
        let sent = match own.has("crlf") {
            true => {
                let mut own = Vec::with_capacity(size + size / 8);
                for byte in data {
                    if *byte == b'\n' {
                        own.push(b'\r');
                    }
                    own.push(*byte);
                }
                own.chunks(1 << 14)
                    .try_for_each(|part| client.write_all(part))
            }
            false => client.write_all(data),
        };
        if let Err(e) = sent {
            return Err(reset(own, &e));
        }
    }
}
/// How long a server may take none of what waits, once there is nothing else to do.
const PATIENCE: Duration = Duration::from_secs(5);
/// What still waits goes out first, and then the end of TLS. It is an error if it does not get
/// there.
fn farewell(own: &Args, mut client: Client<Wire>) -> Result<()> {
    let mut buffer = [0; 1 << 12];
    let (mut before, mut since) = (usize::MAX, Instant::now());
    while !client.get_ref().waiting.is_empty() {
        // The other side may wait until this one reads.
        while matches!(client.read(&mut buffer), Ok(1..)) {}
        let wire = client.get_mut();
        wire.pump().map_err(|e| reset(own, &e))?;
        let left = wire.waiting.len();
        if left == 0 {
            break;
        }
        if left < before {
            (before, since) = (left, Instant::now());
        } else if since.elapsed() >= PATIENCE {
            return fail("s_client: the server did not take all of the input");
        }
        let socket = wire.stream.as_fd();
        poll_any(&[socket], &[socket], 1000).map_err(|e| reset(own, &e))?;
    }
    let wire = client.get_mut();
    wire.blocks = true;
    let _ = wire.stream.set_nonblocking(false);
    let socket = wire.stream.try_clone();
    drop(client);
    // To end with unread bytes would break the connection off, and the server could lose what it
    // has not read yet.
    if let Ok(mut socket) = socket {
        let _ = socket.shutdown(std::net::Shutdown::Write);
        let _ = socket.set_nonblocking(true);
        let mut most = 256;
        while most > 0 && matches!(socket.read(&mut buffer), Ok(1..)) {
            most -= 1;
        }
    }
    Ok(())
}
/// The end of a connection that the other side broke off, with the number of the error as the
/// status.
fn reset(own: &Args, e: &io::Error) -> Fault {
    let number = e.raw_os_error().unwrap_or(1);
    Fault {
        text: match own.has("brief") {
            true => "CONNECTION CLOSED BY SERVER".into(),
            false => format!("read:errno={number}"),
        },
        status: u8::try_from(number).unwrap_or(1),
    }
}
