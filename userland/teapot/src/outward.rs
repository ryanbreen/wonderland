//! TLS to the servers behind this one: what directives such as proxy_ssl_verify say, and the
//! client's side of a connection.
use crate::{
    conf::{Onward, Protocol},
    log::cause,
    read::Fault as Wrong,
    serve::Exchange,
    tls,
    upstream::Raw,
    value::Value,
};
use bu_tls::{
    names, Authorities, Client, Fault, Identity, Reason, Revocations, Session, Trust, Version,
    Watch,
};
use std::{
    future::Future,
    io,
    pin::Pin,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

/// A certificate or a key: a file whose name can have variables, or `data:` with what a file would
/// have.
#[derive(Clone)]
pub struct Named {
    /// How the configuration has it.
    pub word: Vec<u8>,
    pub value: Value,
    /// The folder of the configuration, for a name that begins with a variable. Any other has it in
    /// front already, and gets nothing here.
    pub folder: Rc<Vec<u8>>,
}
impl Named {
    /// The name of the file, or the data. It is empty where nothing is there at all.
    pub fn found(&self, x: &mut Exchange) -> Vec<u8> {
        let mut found = x.expand(&self.value);
        // The data can come from the variable.
        let is_whole = found.starts_with(b"/") || tls::is_data(&found);
        if !is_whole && !found.is_empty() {
            found.splice(..0, self.folder.iter().copied());
        }
        found
    }
}
/// The certificate that this side shows.
pub enum Own {
    None,
    Read(Rc<Identity>),
    /// One that each connection reads.
    Named(Box<[Named; 2]>, Option<Vec<u8>>),
}
/// Who may vouch for a server.
pub struct Trusted {
    pub authorities: Authorities,
    pub revoked: Option<Revocations>,
    pub depth: usize,
}
/// What the settings of a location say.
pub struct Outward {
    /// The oldest and the newest version, if any is left.
    pub versions: Option<(Version, Version)>,
    /// Nothing stands for all, in each of these.
    pub suites: Vec<u16>,
    pub groups: Vec<u16>,
    pub schemes: Vec<u16>,
    /// Whether keys of 1024 bits are enough.
    pub is_short: bool,
    /// Nothing where nobody has to.
    pub trusted: Option<Trusted>,
    pub own: Own,
    pub says_name: bool,
    pub reuses: bool,
    /// What this side speaks inside.
    pub protocol: Protocol,
}
/// All that this side's part of a location depends on, to tell equal ones.
pub fn key(settings: &Onward, protocol: Protocol) -> Vec<Vec<u8>> {
    let file = |own: &Option<Named>| own.as_ref().map(|own| own.word.clone());
    let numbers = format!(
        "{} {:?} {} {} {} {} {:?}",
        protocol.prefix(),
        settings.ssl_protocols,
        settings.ssl_verify,
        settings.ssl_verify_depth,
        settings.ssl_server_name,
        settings.ssl_session_reuse,
        settings.ssl_conf_command,
    );
    [
        Some(numbers.into_bytes()),
        Some(settings.ssl_ciphers.to_vec()),
        settings.ssl_trusted_certificate.clone(),
        settings.ssl_crl.clone(),
        file(&settings.ssl_certificate),
        file(&settings.ssl_certificate_key),
        settings.ssl_password_file.clone(),
    ]
    .map(Option::unwrap_or_default)
    .into()
}

/// What sets one connection with TLS apart from another to the same server. Neither a session nor
/// a connection goes to a request that asks for something else, so that what one location checked
/// counts for no other one.
#[derive(Clone)]
pub struct Safety {
    pub outward: Rc<Outward>,
    /// The name that the server is asked for, and has to prove. It is empty where neither happens.
    pub name: Vec<u8>,
    pub files: Option<[Vec<u8>; 2]>,
}
impl PartialEq for Safety {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.outward, &other.outward)
            && (&self.name, &self.files) == (&other.name, &other.files)
    }
}
impl Safety {
    /// The certificate of this side, or what is wrong with it.
    pub fn identity(&self) -> Result<Option<Rc<Identity>>, String> {
        Ok(match (&self.outward.own, &self.files) {
            (Own::Read(own), _) => Some(Rc::clone(own)),
            (Own::Named(_, passwords), Some(files)) => {
                let own = tls::identity(files, passwords.as_deref());
                let own = own.map_err(|(Wrong::Here(text) | Wrong::Placed(_, text))| text);
                Some(Rc::new(own?))
            }
            _ => None,
        })
    }
}
/// The host of a name that can have a port, without the brackets of an address.
pub fn host(name: &[u8]) -> &[u8] {
    if let Some(rest) = name.strip_prefix(b"[") {
        return rest.split(|byte| *byte == b']').next().unwrap_or(rest);
    }
    match bu_tls::address(name) {
        Some(_) => name,
        None => name.split(|byte| *byte == b':').next().unwrap_or(name),
    }
}

/// The last session with a server.
#[derive(Default)]
pub struct Slot(Mutex<Option<Session>>);
impl Slot {
    fn session(&self) -> Option<Session> {
        let own = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        own.clone()
    }
}
impl Watch for Slot {
    fn session(&self, session: Session) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(session);
    }
}

/// The most that waits to go out before one more part of it. A handshake and a request need less,
/// so this is for a server that asks TLS for one answer after the other, and reads none.
const WAITING: usize = 1 << 20;
/// The socket below TLS. What goes out waits in its memory if the system has no room.
pub struct Pipe(Rc<Raw>);
impl io::Read for Pipe {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}
impl io::Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.waiting() > WAITING {
            return Err(io::Error::other("the server does not read"));
        }
        self.0.put(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Greeting = Pin<Box<dyn Future<Output = io::Result<Client<Pipe>>>>>;
enum State {
    Greeting(Greeting),
    Open(Box<Client<Pipe>>),
    Over,
}
/// One connection with TLS.
pub struct Safe {
    state: State,
    safety: Safety,
    raw: Rc<Raw>,
    /// What went wrong behind the bytes that the last call gave.
    late: Option<io::Error>,
    /// Whether the end came without a word of the server, although it is one to check.
    pub is_cut: bool,
}
impl Safe {
    pub fn new(
        raw: &Rc<Raw>,
        safety: &Safety,
        identity: Option<Rc<Identity>>,
        slot: Option<Arc<Slot>>,
    ) -> Self {
        let own = Rc::clone(&safety.outward);
        let name = safety.name.clone();
        let pipe = Pipe(Rc::clone(raw));
        let greeting = async move {
            let Some((oldest, newest)) = own.versions else {
                return Err(io::Error::other("no protocols available"));
            };
            let session = slot.as_ref().and_then(|slot| slot.session());
            let watch = slot.map(|slot| slot as Arc<dyn Watch>);
            // A name that the protocol has no room for stays here.
            let is_sound = (1..=253).contains(&name.len()) && name.is_ascii() && !name.contains(&0);
            let trusted = own.trusted.as_ref();
            let settings = bu_tls::Settings {
                trust: trusted.map_or(Trust::Anyone, |own| Trust::Only(&own.authorities)),
                revoked: trusted.and_then(|own| own.revoked.as_ref()),
                depth: trusted.map(|own| own.depth),
                identity: identity.as_deref(),
                oldest,
                newest,
                suites: &own.suites,
                groups: &own.groups,
                schemes: &own.schemes,
                short: own.is_short,
                unnamed: true,
                silent: !own.says_name || !is_sound,
                protocols: own.protocol.offers(),
                session: session.as_ref(),
                watch: watch.as_ref(),
                ..Default::default()
            };
            let host = if is_sound { &name[..] } else { b"-" };
            Client::begin(pipe, host, &settings).await
        };
        Self {
            state: State::Greeting(Box::pin(greeting)),
            safety: safety.clone(),
            raw: Rc::clone(raw),
            late: None,
            is_cut: false,
        }
    }
    pub fn is_open(&self) -> bool {
        matches!(self.state, State::Open(_))
    }
    /// Go on with the handshake. False means that more has to come first. The error is a text for
    /// the log.
    pub fn greet(&mut self) -> Result<bool, String> {
        let State::Greeting(greeting) = &mut self.state else {
            return Ok(self.is_open());
        };
        let result = greeting
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
        let flushed = self.raw.flush();
        let client = match result {
            Poll::Pending => return flushed.map(|_| false).map_err(|error| refusal(&error)),
            Poll::Ready(Err(error)) => {
                self.state = State::Over;
                return Err(refusal(&error));
            }
            Poll::Ready(Ok(client)) => client,
        };
        let name = &self.safety.name;
        if self.safety.outward.trusted.is_some() && !client.named(name).fits() {
            self.state = State::Over;
            let name = crate::log::shown(name);
            return Err(format!(
                "upstream SSL certificate does not match \"{name}\""
            ));
        }
        client.keep();
        self.state = State::Open(Box::new(client));
        Ok(true)
    }
    fn client(&mut self) -> io::Result<&mut Client<Pipe>> {
        match &mut self.state {
            State::Open(client) => Ok(client),
            _ => Err(io::ErrorKind::NotConnected.into()),
        }
    }
    /// Put up to so many bytes behind those that are in `out`.
    pub fn read(&mut self, out: &mut Vec<u8>, most: usize) -> io::Result<usize> {
        // Without a word of the server, the end can be that of someone in between. That says
        // little of a server that nobody checks, and many servers just hang up. uWSGI always does.
        let own = &self.safety.outward;
        let is_strict = own.trusted.is_some() && own.protocol != Protocol::Uwsgi;
        let start = out.len();
        let mut error = self.late.take();
        while error.is_none() && out.len() - start < most {
            match self.client()?.pull(out, most - (out.len() - start)) {
                Ok(0) => break,
                Ok(_) => (),
                Err(own) => error = Some(own),
            }
        }
        // An answer to the server, about its keys, may be there now.
        let _ = self.raw.flush();
        let count = out.len() - start;
        match error {
            None => Ok(count),
            Some(error) if count > 0 => {
                let is_early = error.kind() == io::ErrorKind::WouldBlock;
                self.late = Some(error).filter(|_| !is_early);
                Ok(count)
            }
            Some(error) if Fault::of(&error) == Some(Fault::Cut) && !is_strict => {
                self.is_cut = self.safety.outward.trusted.is_some();
                Ok(0)
            }
            Some(error) => Err(error),
        }
    }
    /// Seal some of the bytes, once all that was sealed before is out.
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.raw.flush()? {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let bytes = &bytes[..bytes.len().min(1 << 16)];
        io::Write::write_all(self.client()?, bytes)?;
        self.raw.flush()?;
        Ok(bytes.len())
    }
    /// Say that nothing more comes.
    pub fn end(&mut self) {
        if let State::Open(client) = &mut self.state {
            let _ = client.finish();
        }
    }
    /// Whether something may be there to read, the end included.
    pub fn has_input(&self) -> bool {
        self.late.is_some() || matches!(&self.state, State::Open(client) if client.holds())
    }
    /// Whether the server said nothing that a request would take for its answer.
    pub fn is_quiet(&mut self) -> bool {
        self.late.is_none() && self.client().is_ok_and(Client::quiet)
    }
}

/// Why a handshake failed, as the original's log has it.
fn refusal(error: &io::Error) -> String {
    match Fault::of(error) {
        Some(Fault::Untrusted(reason @ Reason::Path(code))) => {
            let text = reason.text();
            return format!("upstream SSL certificate verify error: ({code}:{text})");
        }
        Some(Fault::Cut) => return "peer closed connection in SSL handshake".into(),
        _ => (),
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof => "peer closed connection in SSL handshake".into(),
        io::ErrorKind::ConnectionReset => {
            format!("peer closed connection in SSL handshake ({})", cause(error))
        }
        _ => format!("SSL_do_handshake() failed ({})", trouble(error)),
    }
}
/// The error of a connection, which TLS can have instead of the system.
pub fn trouble(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(_) => cause(error),
        None => format!("SSL: {error}"),
    }
}
/// The suites of a list, and its level, below 2 of which short keys count. Nothing means that it
/// names none.
pub fn suites(list: &[u8]) -> Option<(Vec<u16>, u8)> {
    if list == b"DEFAULT" {
        return Some((Vec::new(), 2));
    }
    let (older, level) = names::older_suites(list)?;
    Some(([names::usual(Version::Tls13), older].concat(), level))
}

/// The suites where commands name some, next to what the directive has.
pub fn chosen(
    modern: Option<Vec<u16>>,
    older: Option<(Vec<u16>, u8)>,
    (suites, is_short): (Vec<u16>, bool),
) -> (Vec<u16>, bool) {
    let (older, is_short) = match older {
        Some((older, level)) => (older, level < 2),
        None if suites.is_empty() => (names::usual(Version::Tls12), is_short),
        None => {
            let modern = names::usual(Version::Tls13);
            let older = suites.into_iter().filter(|id| !modern.contains(id));
            (older.collect(), is_short)
        }
    };
    let modern = modern.unwrap_or_else(|| names::usual(Version::Tls13));
    ([modern, older].concat(), is_short)
}

#[test]
fn the_host_of_a_name() {
    for (name, own) in [
        ("a.b:44", "a.b"),
        ("[::1]:44", "::1"),
        ("::1", "::1"),
        ("a", "a"),
    ] {
        assert_eq!(host(name.as_bytes()), own.as_bytes());
    }
}
