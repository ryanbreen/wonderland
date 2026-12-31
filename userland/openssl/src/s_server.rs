//! `openssl s_server`: a small server of TLS, to try a certificate and a client with. It serves
//! one connection after the other.
//!
//! It never shows the secrets of a session.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Missing, Number, Rest, Row, SOURCES},
    fail, fault,
    files::Out,
    keys, text,
    tls::{self, Terms},
    trust, Result,
};
use bu_sys::{
    terminal::{poll_any, poll_inputs},
    Entry,
};
use bu_tls::{
    names, printable,
    server::{Callers, Failure, Keeps, Keys, Server, Sessions, Site, Sites, TicketKey},
    x509::View,
    Version,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::OsString,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::{fd::AsFd, unix::ffi::OsStringExt},
    path::{Component, Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

const OPTIONS: &[Row] = &[
    (
        "accept",
        Any("[HOST:]PORT"),
        "where to wait for clients, which is port 4433 without this",
    ),
    ("port", Number, "the port"),
    ("4", Flag, "only IPv4"),
    ("6", Flag, "only IPv6"),
    ("naccept", Count, "end after so many connections"),
    (
        "cert",
        Any("FILE"),
        "the certificate, or server.pem without this",
    ),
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
    (
        "servername",
        Any("NAME"),
        "clients that ask for this name get the second certificate",
    ),
    (
        "cert2",
        Any("FILE"),
        "the second certificate, or server2.pem without this",
    ),
    ("key2", Any("FILE"), "its private key"),
    (
        "verify",
        Number,
        "ask for a certificate with so many authorities above it",
    ),
    (
        "Verify",
        Number,
        "the same, and turn away a client that shows none",
    ),
    (
        "verify_return_error",
        Flag,
        "turn away a client whose certificate does not count",
    ),
    ("nameopt", Any("LIST"), "how names are shown"),
    (
        "alpn",
        Any("LIST"),
        "the protocols to agree on, the preferred one first",
    ),
    ("serverpref", Flag, "the order of this side's suites counts"),
    (
        "www",
        Flag,
        "answer each request with a page about the connection",
    ),
    (
        "WWW",
        Flag,
        "answer requests with the files of this directory",
    ),
    (
        "HTTP",
        Flag,
        "the same for files that begin with the header of the answer",
    ),
    (
        "rev",
        Flag,
        "send each line back with its letters the other way round",
    ),
    ("brief", Flag, "sum each connection up in a few lines"),
    ("quiet", Flag, "show only what clients send"),
    ("crlf", Flag, "send each line with CR and LF at its end"),
    (
        "num_tickets",
        Number,
        "how many tickets a new client of TLS 1.3 gets, which is 2 without this",
    ),
    (
        "no_cache",
        Flag,
        "keep no session here, which counts with -no_ticket",
    ),
    ("CRL", Missing, ""),
    ("CRLform", Missing, ""),
    ("anti_replay", Missing, ""),
    ("cert2form", Missing, ""),
    ("context", Missing, ""),
    ("crl_download", Missing, ""),
    ("dcert", Missing, ""),
    ("dcert_chain", Missing, ""),
    ("dcertform", Missing, ""),
    ("dhparam", Missing, ""),
    ("dkey", Missing, ""),
    ("dkeyform", Missing, ""),
    ("dpass", Missing, ""),
    ("ext_cache", Missing, ""),
    ("http_server_binmode", Missing, ""),
    ("id_prefix", Missing, ""),
    ("ign_eof", Missing, ""),
    ("ignore_unexpected_eof", Missing, ""),
    ("listen", Missing, ""),
    ("max_early_data", Missing, ""),
    ("no_anti_replay", Missing, ""),
    ("no_ca_names", Missing, ""),
    ("no_dhe", Missing, ""),
    ("no_ign_eof", Missing, ""),
    ("no_proxy", Missing, ""),
    ("no_resume_ephemeral", Missing, ""),
    ("nocert", Missing, ""),
    ("proxy", Missing, ""),
    ("psk_hint", Missing, ""),
    ("recv_max_early_data", Missing, ""),
    ("sendfile", Missing, ""),
    ("servername_fatal", Missing, ""),
    ("srpuserseed", Missing, ""),
    ("srpvfile", Missing, ""),
    ("stateless", Missing, ""),
    ("status_file", Missing, ""),
    ("status_timeout", Missing, ""),
    ("status_url", Missing, ""),
    ("status_verbose", Missing, ""),
    ("unlink", Missing, ""),
    ("verify_quiet", Missing, ""),
    ("zerocopy_sendfile", Missing, ""),
];

/// The most sessions that are kept here.
const SESSIONS: usize = 1024;
/// How long clients can go on with a session.
const LIFE: Duration = Duration::from_secs(7200);
/// The sessions without tickets, the oldest first.
#[derive(Default)]
struct Cache(RefCell<VecDeque<([u8; 32], Vec<u8>)>>);
impl Sessions for Cache {
    fn put(&self, name: &[u8; 32], state: &[u8]) {
        let mut own = self.0.borrow_mut();
        if own.len() == SESSIONS {
            own.pop_front();
        }
        own.push_back((*name, state.to_vec()));
    }
    fn get(&self, name: &[u8]) -> Option<Vec<u8>> {
        let own = self.0.borrow();
        let own = own.iter().find(|own| own.0 == name);
        own.map(|own| own.1.clone())
    }
}
/// The key of the tickets, which lives as long as the server.
struct Key(TicketKey);
impl Keys for Key {
    fn keys(&self) -> Vec<TicketKey> {
        vec![self.0.clone()]
    }
}

/// The site for all clients, and one for those that ask for its name.
struct Both(Rc<Site>, Option<(String, Rc<Site>)>);
impl Sites for Both {
    fn site(&self, name: Option<&[u8]>) -> Option<Rc<Site>> {
        let second = self
            .1
            .as_ref()
            .filter(|(own, _)| name.is_some_and(|name| name.eq_ignore_ascii_case(own.as_bytes())));
        Some(Rc::clone(second.map_or(&self.0, |own| &own.1)))
    }
}

/// Where to listen: all addresses, or those of a host.
fn listener(own: &Args) -> Result<(TcpListener, bool)> {
    let accept = own.text("accept");
    let place = accept.as_deref().unwrap_or("4433");
    let (host, port) = match place.rsplit_once(':') {
        Some((host, port)) => (host.trim_start_matches('[').trim_end_matches(']'), port),
        None => ("*", place),
    };
    let port = own.text("port").unwrap_or(port.into());
    let number: u16 = port
        .parse()
        .map_err(|_| fault(format!("s_server: {port} is no port")))?;
    let family = match (own.has("4"), own.has("6")) {
        (true, _) => bu_inet::Family::V4,
        (_, true) => bu_inet::Family::V6,
        _ => bu_inet::Family::Any,
    };
    let places: Vec<SocketAddr> = match host {
        "*" | "" => {
            let all = [([0u16; 8], number).into(), ([0u8; 4], number).into()];
            let fits = |own: &SocketAddr| match family {
                bu_inet::Family::V4 => own.is_ipv4(),
                bu_inet::Family::V6 => own.is_ipv6(),
                _ => true,
            };
            all.into_iter().filter(fits).collect()
        }
        host => bu_inet::endpoints_of(host.as_bytes(), number, family)
            .map_err(|e| fault(format!("s_server: {host}: {}", bu_inet::lookup_reason(&e))))?,
    };
    // The first one that works takes IPv4 clients too where the system can do that.
    match TcpListener::bind(&places[..]) {
        Ok(own) => Ok((own, number == 0)),
        Err(e) => fail(format!("s_server: {place}: {}", bu_diag::file_error(&e))),
    }
}

/// Whose clients count, if the server asks for a certificate.
fn callers(own: &Args) -> Result<Option<Callers>> {
    let (may, must) = (own.number("verify"), own.number("Verify"));
    let Some(depth) = must.or(may) else {
        return Ok(None);
    };
    let more = if must.is_some() {
        ", must return a certificate"
    } else {
        ""
    };
    bu_sys::eprintln!("verify depth is {depth}{more}");
    let mut all = String::new();
    for raw in trust::stores(own)? {
        all += &bu_cipher::pem::encode("CERTIFICATE", &raw);
    }
    let told = own.has("CAfile") || own.has("CApath") || own.has("CAstore");
    // Only those that an option names are worth telling.
    let (shown, hidden) = if told { (&all[..], "") } else { ("", &all[..]) };
    let depth = usize::try_from(depth).unwrap_or_default();
    Ok(Callers::new(
        shown.as_bytes(),
        hidden.as_bytes(),
        None,
        depth,
        Keeps::Good,
    ))
}

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, tls::OPTIONS, trust::STORES, SOURCES];
    let own = match Args::read("s_server", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Wait for clients with TLS, show what they send, and send what is typed.\n\
                         A line that begins with q ends a connection, and Q ends the server too.";
            return super::help("s_server [OPTION]...", about, tables);
        }
    };
    let terms = Terms::read(&own)?;
    if terms.oldest() < Version::Tls12 {
        return fail("s_server: TLS before 1.2 is not built");
    }
    let look = trust::look(&own)?;
    let mut callers = callers(&own)?.map(Rc::new);
    let random = bu_cipher::random::<48>().map_err(|_| super::make::no_random())?;
    let tickets = TicketKey::new(&random).map(|own| Rc::new(Key(own)) as Rc<dyn Keys>);
    let tickets = tickets.filter(|_| !own.has("no_ticket"));
    let is_kept = tickets.is_none() && !own.has("no_cache");
    let cache = is_kept.then(|| Rc::new(Cache::default()) as Rc<dyn Sessions>);
    let count = own.number("num_tickets").unwrap_or(2);
    let count = u8::try_from(count)
        .map_err(|_| fault(format!("s_server: {count} is no number of tickets")))?;
    let mut site = |options: [&str; 3], usual: &str| -> Result<Rc<Site>> {
        let [certificate, key, chain] = options.map(|name| match name {
            "" => None,
            name => own.value(name),
        });
        let certificate = certificate.unwrap_or(usual.as_ref());
        let found = tls::identity(&own, "server", [Some(certificate), key, chain])?;
        let mut site = Site::new(found.into_iter().map(|own| (Rc::new(own), None)).collect());
        site.versions.clone_from(&terms.versions);
        site.prefers_own = own.has("serverpref");
        site.protocols = tls::protocols(&own)?;
        site.schemes.clone_from(&terms.schemes);
        site.life = LIFE;
        site.count = count;
        site.tickets.clone_from(&tickets);
        site.sessions.clone_from(&cache);
        if !terms.suites.is_empty() {
            site.suites.clone_from(&terms.suites);
        }
        if !terms.groups.is_empty() {
            site.groups.clone_from(&terms.groups);
        }
        if let Some(own) = &mut callers {
            site.ask(Rc::clone(own));
        }
        Ok(Rc::new(site))
    };
    let second = match own.text("servername") {
        Some(name) => {
            let site = site(["cert2", "key2", ""], "server2.pem")?;
            Some((name.into_owned(), site))
        }
        None => None,
    };
    let sites = Both(site(["cert", "key", "cert_chain"], "server.pem")?, second);

    let (listener, any) = listener(&own)?;
    let mut out = Out::standard();
    if !own.has("quiet") && !own.has("brief") {
        match listener.local_addr() {
            Ok(place) if any => out.line(format!("ACCEPT {place}")),
            _ => out.line("ACCEPT"),
        }
        out.finished()?;
    }
    let mut left = own.number("naccept");
    let input = bu_sys::stdin();
    let mut input = input.map_err(|e| fault(format!("s_server: {}", bu_diag::file_error(&e))))?;
    while left != Some(0) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            // A client that went away before its turn.
            Err(e) if e.kind() == ErrorKind::ConnectionAborted => continue,
            Err(e) => return fail(format!("s_server: {}", bu_diag::file_error(&e))),
        };
        left = left.map(|own| own - 1);
        let mut visit = Visit {
            own: &own,
            sites: &sites,
            look,
            stream,
            server: Server::default(),
            out: &mut out,
            end: None,
        };
        let ended = visit.serve(&mut input);
        out.finished()?;
        match ended {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(e) => bu_sys::eprintln!("ERROR\ns_server: {e}"),
        }
    }
    Ok(())
}

/// A file of a folder. A link can lead to one, but not out of the folder. Each part of the path is
/// opened from the open folder before it, and links are followed here, so that nobody who changes
/// something meanwhile can lead this anywhere else.
fn served(top: &Path, path: &Path) -> io::Result<File> {
    let refused = || io::Error::from(ErrorKind::PermissionDenied);
    let parts = |path: &Path| -> Vec<OsString> {
        let own = path.components().rev();
        let own = own.filter(|own| matches!(own, Component::Normal(_) | Component::ParentDir));
        own.map(|own| own.as_os_str().to_owned()).collect()
    };
    let real = top.canonicalize()?;
    let whole = Entry {
        parent: None,
        name: &real,
    };
    let mut folders = vec![whole.pin_directory()?];
    let mut left = parts(path);
    let mut links = 0;
    while let Some(name) = left.pop() {
        if name == ".." {
            folders.pop();
            if folders.is_empty() {
                return Err(refused());
            }
            continue;
        }
        let entry = Entry {
            parent: folders.last(),
            name: name.as_ref(),
        };
        if entry.status()?.is_symlink() {
            links += 1;
            if links > 40 {
                return Err(refused());
            }
            let mut to = PathBuf::from(OsString::from_vec(entry.read_link(4096)?));
            if to.is_absolute() {
                to = to.canonicalize()?;
                to = to.strip_prefix(&real).map_err(|_| refused())?.into();
                folders.truncate(1);
            }
            left.extend(parts(&to));
        } else if left.is_empty() {
            let file = entry.open_read_nofollow()?;
            return match file.metadata()?.is_file() {
                true => Ok(file),
                false => Err(refused()),
            };
        } else {
            let next = entry.pin_directory_nofollow()?;
            folders.push(next);
        }
    }
    Err(refused())
}

struct Visit<'a> {
    own: &'a Args,
    sites: &'a Both,
    look: super::names::Look,
    stream: TcpStream,
    server: Server,
    out: &'a mut Out,
    /// When a client has to have said what it wants, or to have taken more of the answer.
    end: Option<Instant>,
}
/// How long the handshake of a client can take, or its request, since the others wait meanwhile.
const PATIENCE: Duration = Duration::from_secs(30);
/// The most that a request can have before its end.
const REQUEST: usize = 1 << 14;
/// The most that waits for a client that does not read.
const ROOM: usize = 1 << 16;
impl Visit<'_> {
    /// Take what the client has sent. False at its end.
    fn take(&mut self) -> io::Result<bool> {
        let mut buffer = [0; 1 << 14];
        let size = match self.stream.read(&mut buffer) {
            Ok(size) => size,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                return Ok(true)
            }
            Err(e) => return Err(e),
        };
        if size == 0 {
            return match self.server.is_over() {
                true => Ok(false),
                false => Err(io::Error::other("the client ended the connection")),
            };
        }
        let taken = self.server.take(&buffer[..size], self.sites);
        if let Err(Failure(_, why)) = taken {
            let _ = self.stream.set_nonblocking(false);
            let _ = self.stream.write_all(&self.server.out);
            return Err(io::Error::other(why));
        }
        Ok(!self.server.is_over() || !self.server.plain.is_empty())
    }
    /// Send what waits, as far as the client takes it.
    fn pump(&mut self) -> io::Result<()> {
        let mut at = 0;
        while at < self.server.out.len() {
            match self.stream.write(&self.server.out[at..]) {
                Ok(size) => at += size,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        self.server.out.drain(..at);
        Ok(())
    }
    /// The end of TLS goes out behind all that waits, and the connection ends.
    fn close(&mut self) -> io::Result<()> {
        self.server.close();
        self.stream.set_nonblocking(false)?;
        self.stream.write_all(&self.server.out)?;
        self.server.out.clear();
        self.stream.shutdown(std::net::Shutdown::Write)?;
        // An end with unread bytes would take the last answer back from the client.
        self.stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut rest = [0; 4096];
        let mut most = 256;
        while most > 0 && matches!(self.stream.read(&mut rest), Ok(1..)) {
            most -= 1;
        }
        Ok(())
    }
    /// Serve one client. True when the server has to end as well.
    fn serve(&mut self, input: &mut (impl Read + AsFd)) -> io::Result<bool> {
        self.stream.set_nodelay(true)?;
        // A client that takes nothing keeps no one waiting for ever either.
        self.stream.set_write_timeout(Some(PATIENCE))?;
        let end = Instant::now() + PATIENCE;
        while !self.server.is_open() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::other("the client did not finish the handshake"));
            }
            self.stream.set_read_timeout(Some(left))?;
            if !self.take()? {
                return Ok(false);
            }
            self.stream.write_all(&self.server.out)?;
            self.server.out.clear();
        }
        if let Some(why) = self.judge() {
            self.close()?;
            return Err(io::Error::other(why));
        }
        self.report();
        self.out
            .finished()
            .map_err(|own| io::Error::other(own.text))?;
        self.stream.set_nonblocking(true)?;
        let ended = if ["www", "WWW", "HTTP"].iter().any(|own| self.own.has(own)) {
            self.end = Some(Instant::now() + PATIENCE);
            self.answer().map(|()| false)
        } else if self.own.has("rev") {
            self.reverse().map(|()| false)
        } else {
            self.pass(input)
        };
        if !self.own.has("quiet") {
            let _ = self.out.finished();
            let line = "CONNECTION CLOSED";
            match self.own.has("rev") || self.own.has("brief") {
                true => bu_sys::eprintln!("{line}"),
                false => self.out.line(line),
            }
        }
        ended
    }
    /// What is wrong with a client that has to go.
    fn judge(&self) -> Option<&'static str> {
        let Some(caller) = &self.server.agreed.caller else {
            return self
                .own
                .has("Verify")
                .then_some("the client did not return a certificate");
        };
        let holder = trust::holder(&caller.certificate, self.look);
        let holder = String::from_utf8_lossy(&holder);
        if caller.verdict != 0 {
            let (code, text) = (caller.verdict, caller.text());
            bu_sys::eprintln!("depth=0 {holder}\nverify error:num={code}:{text}");
            if self.own.has("verify_return_error") {
                return Some("the certificate of the client was refused");
            }
        } else if !self.own.has("brief") {
            bu_sys::eprintln!("depth=0 {holder}");
        }
        if !self.own.has("brief") {
            bu_sys::eprintln!("verify return:1");
        }
        None
    }
    /// The names of the suites and of the groups that the client offered.
    fn offered(&self) -> (String, String) {
        let agreed = &self.server.agreed;
        let suites = agreed.suites.iter().filter_map(|own| names::suite(*own));
        let groups = agreed.groups.iter().filter_map(|own| {
            names::GROUPS
                .iter()
                .find(|row| row.1 == *own)
                .map(|row| row.0)
        });
        (
            suites.collect::<Vec<_>>().join(":"),
            groups.collect::<Vec<_>>().join(":"),
        )
    }
    fn report(&mut self) {
        if self.own.has("quiet") {
            return;
        }
        let agreed = &self.server.agreed;
        let version = tls::version(agreed.version.unwrap_or(Version::Tls12));
        let suite = agreed.suite().unwrap_or_default();
        let (suites, groups) = self.offered();
        let exchange = tls::exchange(agreed.group(), 0);
        if self.own.has("brief") || self.own.has("rev") {
            bu_sys::eprintln!("CONNECTION ESTABLISHED\nProtocol version: {version}");
            bu_sys::eprintln!("Client cipher list: {suites}\nCiphersuite: {suite}");
            match &agreed.caller {
                Some(own) => {
                    let holder = trust::holder(&own.certificate, self.look);
                    bu_sys::eprintln!("Peer certificate: {}", String::from_utf8_lossy(&holder));
                    match own.verdict {
                        0 => bu_sys::eprintln!("Verification: OK"),
                        _ => bu_sys::eprintln!("Verification error: {}", own.text()),
                    }
                }
                None => bu_sys::eprintln!("No peer certificate or raw public key"),
            }
            bu_sys::eprintln!("Supported groups: {groups}");
            if let Some(own) = exchange {
                bu_sys::eprintln!("{own}");
            }
            return;
        }
        if self.own.has("www") || self.own.has("WWW") || self.own.has("HTTP") {
            return;
        }
        let out = &mut *self.out;
        if let Some(own) = &agreed.caller {
            out.line("Client certificate");
            keys::put(out, false, "CERTIFICATE", &own.certificate);
            if let Some(own) = View::read(&own.certificate) {
                out.line(self.look.titled("subject=", own.subject, 0));
                out.line(self.look.titled("issuer=", own.issuer, 0));
            }
        }
        out.line(format!(
            "Client cipher list: {suites}\nSupported groups: {groups}"
        ));
        if let Some(own) = exchange {
            out.line(own);
        }
        if let Some(own) = &agreed.name {
            out.add("Server name asked for: ");
            out.line(printable(own));
        }
        if let Some(own) = &agreed.protocol {
            out.add("ALPN protocols selected: ");
            out.line(printable(own));
        }
        out.line(format!("Protocol: {version}\nCIPHER is {suite}"));
        if agreed.is_resumed {
            out.line("Reused session-id");
        }
    }
    /// Wait until the client sends something, or takes what waits.
    fn wait(&mut self) -> io::Result<()> {
        let socket = self.stream.as_fd();
        let writers = if self.server.out.is_empty() {
            Vec::new()
        } else {
            vec![socket]
        };
        // While much waits, there is no use in reading more.
        let readers = if self.server.out.len() < ROOM {
            vec![socket]
        } else {
            Vec::new()
        };
        let Some(end) = self.end else {
            return poll_any(&readers, &writers, -1);
        };
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::other("the client was silent for too long"));
        }
        poll_any(&readers, &writers, left.as_millis() as i32 + 1)
    }
    /// Pass on what comes from both sides.
    fn pass(&mut self, input: &mut (impl Read + AsFd)) -> io::Result<bool> {
        let quiet = self.own.has("quiet") || self.own.has("brief");
        let mut open = true;
        let mut buffer = vec![0; 1 << 14];
        loop {
            let plain = std::mem::take(&mut self.server.plain);
            let shown = self.out.foreign(&plain).and_then(|()| self.out.finished());
            shown.map_err(|own| io::Error::other(own.text))?;
            if self.server.is_over() {
                if !quiet {
                    self.out.line("DONE");
                }
                self.close()?;
                return Ok(false);
            }
            self.pump()?;
            if !open || !self.server.out.is_empty() {
                self.wait()?;
                self.take()?;
                continue;
            }
            let ready = poll_inputs(&[self.stream.as_fd(), input.as_fd()], -1)?;
            if ready[0] && !self.take()? {
                continue;
            }
            if !ready[1] {
                continue;
            }
            let size = input.read(&mut buffer)?;
            let first = buffer[..size].first().copied();
            if first.is_none() && quiet {
                open = false;
                continue;
            }
            if first.is_none() || !quiet && matches!(first, Some(b'q' | b'Q')) {
                self.out.line("DONE");
                self.close()?;
                return Ok(first != Some(b'q'));
            }
            if let Some(letter @ (b'r' | b'R' | b'P' | b'S' | b'k' | b'K' | b'c')) =
                first.filter(|_| !quiet)
            {
                let letter = char::from(letter);
                bu_sys::eprintln!("s_server: The command {letter} is not built");
                continue;
            }
            let data = &buffer[..size];
            match self.own.has("crlf") {
                true => {
                    let ended = |b: &u8| if *b == b'\n' { vec![13, 10] } else { vec![*b] };
                    let own: Vec<u8> = data.iter().flat_map(ended).collect();
                    self.server.send(&own, 1 << 14)?;
                }
                false => self.server.send(data, 1 << 14)?,
            }
        }
    }
    /// Wait for a line of the client, without its end. None when there is no other.
    fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(at) = self.server.plain.iter().position(|b| *b == b'\n') {
                let mut own: Vec<u8> = self.server.plain.drain(..=at).collect();
                own.pop();
                if own.last() == Some(&b'\r') {
                    own.pop();
                }
                return Ok(Some(own));
            }
            if self.server.is_over() {
                return Ok(None);
            }
            if self.server.plain.len() > REQUEST {
                return Err(io::Error::other("a line of the client is too long"));
            }
            self.pump()?;
            self.wait()?;
            self.take()?;
        }
    }
    fn reverse(&mut self) -> io::Result<()> {
        while let Some(mut own) = self.line()? {
            if own == b"CLOSE" {
                break;
            }
            own.reverse();
            own.push(b'\n');
            self.server.send(&own, 1 << 14)?;
            self.pump()?;
        }
        self.close()
    }
    /// Answer one request of HTTP.
    fn answer(&mut self) -> io::Result<()> {
        let first = loop {
            match self.line()? {
                None => return self.close(),
                Some(own) if own.starts_with(b"GET ") => break own,
                Some(_) => {}
            }
        };
        // The rest of its header.
        while self.line()?.is_some_and(|own| !own.is_empty()) {}
        let path = first[4..].split(|b| *b == b' ').next().unwrap_or_default();
        let path = path.strip_prefix(b"/").unwrap_or(path);
        let path = String::from_utf8_lossy(path).into_owned();
        if self.own.has("www") || path == "stats" {
            let page = self.page();
            self.say("text/html", page.as_bytes(), true)?;
            return self.close();
        }
        let shown = String::from_utf8_lossy(&printable(path.as_bytes())).into_owned();
        let mut steps = Path::new(&path).components();
        let inside = steps.all(|own| matches!(own, Component::Normal(_)));
        let wrong = if !inside || path.contains(':') {
            format!("'{shown}' is an invalid path\r\n")
        } else if Path::new(&path).is_dir() {
            format!("'{shown}' is a directory\r\n")
        } else {
            match served(Path::new("."), Path::new(&path)) {
                Err(_) => format!("Error opening '{shown}'\r\n"),
                Ok(mut file) => {
                    bu_sys::eprintln!("FILE:{shown}");
                    let last = path.rsplit('.').next().unwrap_or_default();
                    let html = path.contains('.') && matches!(last, "html" | "htm" | "php");
                    let kind = if html { "text/html" } else { "text/plain" };
                    self.say(kind, b"", !self.own.has("HTTP"))?;
                    let mut buffer = vec![0; 1 << 16];
                    loop {
                        let size = file.read(&mut buffer)?;
                        if size == 0 {
                            return self.close();
                        }
                        self.server.send(&buffer[..size], 1 << 14)?;
                        self.pump()?;
                        self.end = Some(Instant::now() + PATIENCE);
                        while !self.server.out.is_empty() {
                            self.wait()?;
                            self.take()?;
                            self.pump()?;
                            // A client that is gone does not take the rest.
                            if self.server.is_over() || self.server.plain.len() > REQUEST {
                                return Ok(());
                            }
                        }
                    }
                }
            }
        };
        self.say("text/plain", wrong.as_bytes(), true)?;
        self.close()
    }
    fn say(&mut self, kind: &str, body: &[u8], header: bool) -> io::Result<()> {
        if header {
            let own = format!("HTTP/1.0 200 ok\r\nContent-type: {kind}\r\n\r\n");
            self.server.send(own.as_bytes(), 1 << 14)?;
        }
        self.server.send(body, 1 << 14)
    }
    /// A page about the connection. It does not have the command line, which can have a password.
    fn page(&self) -> String {
        let agreed = &self.server.agreed;
        let version = tls::version(agreed.version.unwrap_or(Version::Tls12));
        let (suites, groups) = self.offered();
        let name = agreed
            .name
            .as_deref()
            .map(printable)
            .unwrap_or(b"none".to_vec());
        let mut own = format!(
            "s_server\n\nProtocol: {version}\nCipher: {}\nServer name asked for: {}\nCiphers that \
             the client offered: {suites}\nGroups that it offered: {groups}\n",
            agreed.suite().unwrap_or_default(),
            String::from_utf8_lossy(&name),
        );
        if let Some(line) = tls::exchange(agreed.group(), 0) {
            own += &line;
            own.push('\n');
        }
        match agreed.caller.as_ref() {
            None => own += "no client certificate available\n",
            Some(caller) => {
                own += &format!(
                    "Verification: {}\nClient certificate\n",
                    tls::verdict(caller.verdict)
                );
                if let Some(view) = View::read(&caller.certificate) {
                    let shown = text::certificate(&view, text::Parts::default(), None);
                    own += &String::from_utf8_lossy(&shown);
                }
            }
        }
        let own = own
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!("<!DOCTYPE html>\n<html><body><pre>\n{own}</pre></body></html>\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::symlink,
        sync::atomic::{AtomicBool, Ordering::Relaxed},
    };

    /// A link leads to a file inside of the folder, and to none outside, also when someone puts one
    /// in the place of a folder all the time.
    #[test]
    fn no_way_out_of_the_folder() {
        let base = std::env::temp_dir().join(format!("openssl-served-{}", std::process::id()));
        let (top, outside) = (base.join("top"), base.join("outside"));
        fs::create_dir_all(top.join("sub/more")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(top.join("sub/file"), "inside").unwrap();
        fs::write(outside.join("file"), "outside").unwrap();
        symlink("../sub/./more/../file", top.join("sub/near")).unwrap();
        symlink(top.join("sub/file"), top.join("whole")).unwrap();
        symlink("sub", top.join("folder")).unwrap();
        symlink("../outside/file", top.join("out")).unwrap();
        symlink("../../outside", top.join("sub/up")).unwrap();
        symlink(outside.join("file"), top.join("away")).unwrap();
        symlink("round", top.join("round")).unwrap();
        let read = |path: &str| {
            let own = served(&top, Path::new(path)).map(io::read_to_string);
            own.and_then(|own| own).map_err(|own| own.kind())
        };
        for path in [
            "sub/file",
            "sub/near",
            "whole",
            "folder/file",
            "folder/near",
        ] {
            assert_eq!(read(path).as_deref(), Ok("inside"), "{path}");
        }
        for path in ["out", "sub/up/file", "away", "round", "sub", "sub/none"] {
            assert!(read(path).is_err(), "{path}");
        }

        symlink("../outside", top.join("other")).unwrap();
        let done = AtomicBool::new(false);
        let mut found = 0;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let name = |name: &str| top.join(name);
                while !done.load(Relaxed) {
                    for (from, to) in [
                        ("sub", "kept"),
                        ("other", "sub"),
                        ("sub", "other"),
                        ("kept", "sub"),
                    ] {
                        fs::rename(name(from), name(to)).unwrap();
                    }
                }
            });
            for _ in 0..50_000 {
                let own = read("sub/file");
                if own.as_deref() == Ok("outside") {
                    found += 1;
                }
            }
            done.store(true, Relaxed);
        });
        fs::remove_dir_all(&base).unwrap();
        assert_eq!(found, 0);
    }
}
