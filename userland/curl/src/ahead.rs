//! The first request ahead of the handshake, for --tls-earlydata. A session of
//! TLS 1.3 can let the client send some bytes along with its first message (RFC
//! 8446 section 4.2.10). So the handshake waits until the request, and as much
//! of its body as fits, is there to go with it.
use super::*;
use crate::body::{Body, PIECE};
use crate::connect::{Stream, Wire};
use crate::report::Report;
use crate::tls::{self, Early, Peer, Sessions, Side, Terms};
use crate::trace;
use crate::transfer::held;
use bu_http::Pace;
use bu_tls::{Client, Session, Version};
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What a request and the stream that waits for it tell each other.
pub(crate) struct Ahead {
    /// The request is not complete, so only a full load starts the handshake.
    gathers: AtomicBool,
    /// How many more bytes the handshake waits for at most.
    room: AtomicUsize,
    /// What -v shows of the request once it is out.
    said: Mutex<Option<Said>>,
    done: Mutex<Option<Done>>,
}
/// The header of a request, and the body if all of it goes ahead.
struct Said {
    header: Vec<u8>,
    body: Option<Body>,
}
/// How the handshake ended, and how many bytes the server took ahead of it, or
/// refused, which is less than 0.
struct Done {
    result: Result<i64>,
    verdict: u8,
    certificates: Vec<Vec<u8>>,
    end: Instant,
}
impl Ahead {
    /// Whether the handshake is still to come.
    pub(crate) fn waits(&self) -> bool {
        self.gathers.load(Relaxed)
    }
    /// Whether the handshake failed.
    pub(crate) fn failed(&self) -> bool {
        let done = held(&self.done);
        done.as_ref().is_some_and(|done| done.result.is_err())
    }
    /// The next flush or read starts the handshake.
    pub(crate) fn go(&self) {
        self.gathers.store(false, Relaxed);
    }
    /// Wait for no more of the body than its rate allows at once.
    pub(crate) fn limit(&self, pace: &mut Pace) {
        if let Some(count) = pace.ahead().filter(|_| self.waits()) {
            self.room.fetch_min(count, Relaxed);
        }
    }
    /// Show this header right after the bytes that go ahead.
    pub(crate) fn say(&self, header: Vec<u8>) {
        *held(&self.said) = Some(Said { header, body: None });
    }
    /// The same for a body that goes ahead in whole.
    pub(crate) fn add(&self, body: &Body) {
        if let Some(said) = &mut *held(&self.said) {
            said.body = Some(body.clone());
        }
    }
    fn show(&self) {
        let Some(said) = held(&self.said).take() else {
            return;
        };
        trace::asked(&said.header);
        if let Some(body) = said.body {
            loaded(&body);
        }
    }
    /// Put what the handshake found where the user can ask for it.
    pub(crate) fn report(&self, info: &mut Report) -> Result<()> {
        let Some(done) = held(&self.done).take() else {
            return Ok(());
        };
        info.verdicts.0 = done.verdict;
        if !done.certificates.is_empty() {
            info.certificates = done.certificates;
        }
        info.early = done.result?;
        info.secure += done.end.saturating_duration_since(info.hop);
        Ok(())
    }
}
/// Show that the whole body of a request over HTTP/2 went out.
pub(crate) fn loaded(body: &Body) {
    let count = body.len();
    let (mut at, mut room) = (0, Vec::new());
    let most = if body.lies() { PIECE } else { usize::MAX };
    // A file comes again in pieces, and without a dump, the first one tells enough.
    while trace::on() && at < count && (at == 0 || trace::dumps()) {
        match body.piece(at, most, &mut room) {
            Ok(bytes) if !bytes.is_empty() => {
                trace::sent(bytes);
                at += bytes.len() as u64;
            }
            _ => break,
        }
    }
    trace::info(&format!("upload completely sent off: {count} bytes"));
}

/// A connection whose handshake waits for the first request.
struct Later {
    ahead: Arc<Ahead>,
    state: State,
}
enum State {
    Waits(Box<Start>),
    Open(Box<Client<Wire>>),
    Lost,
}
struct Start {
    opts: Options,
    terms: Terms,
    own: bool,
    host: Vec<u8>,
    port: u16,
    protocol: Vec<u8>,
    sessions: Arc<Sessions>,
    session: Box<Session>,
    wire: Wire,
    data: Vec<u8>,
}

/// Whether a request can go ahead of the handshake. The reference does it with
/// a session that has a protocol, and not through a proxy.
pub(crate) fn fits(opts: &Options, peer: &Peer, session: &Session) -> bool {
    let known = |name| peer.protocols.contains(&name);
    opts.has("tls-earlydata")
        && session.version() == Version::Tls13
        && session.early() > 0
        && session.protocol().is_some_and(known)
}
/// Let the handshake wait for the request.
pub(crate) fn wait(
    opts: &Options,
    peer: &Peer,
    session: Box<Session>,
    wire: Wire,
) -> Result<(Wire, Arc<Ahead>)> {
    let terms = Terms::read(opts, peer)?;
    let protocol = session.protocol().unwrap_or_default().to_vec();
    let name = String::from_utf8_lossy(&protocol);
    let most = session.early();
    // As much as the reference sends in one go. Over HTTP/2 that is far below the
    // window that the server gives a client before it says anything.
    let load = if protocol == b"h2" { 1 << 14 } else { 1 << 16 };
    trace::info(&format!("SSL reusing session with ALPN '{name}'"));
    trace::info(&format!(
        "SSL session allows {most} bytes of early data, reusing ALPN '{name}'"
    ));
    trace::info(&format!(
        "ALPN: deferred handshake for early data using '{name}'."
    ));
    let ahead = Arc::new(Ahead {
        gathers: AtomicBool::new(true),
        room: AtomicUsize::new(most.min(load)),
        said: Mutex::default(),
        done: Mutex::default(),
    });
    let start = Start {
        opts: opts.copy(),
        terms,
        own: peer.own,
        host: peer.server.0.to_vec(),
        port: peer.server.1,
        protocol,
        sessions: peer.sessions.clone(),
        session,
        wire,
        data: Vec::new(),
    };
    let later = Later {
        ahead: ahead.clone(),
        state: State::Waits(Box::new(start)),
    };
    Ok((Box::new(later), ahead))
}

impl Later {
    /// Do the handshake, with the bytes that are there ahead of it. What the
    /// server refuses of them goes out again, now under its protection.
    fn start(&mut self) -> io::Result<()> {
        let State::Waits(start) = std::mem::replace(&mut self.state, State::Lost) else {
            return Err(ErrorKind::NotConnected.into());
        };
        let ahead = &self.ahead;
        ahead.go();
        let peer = Peer {
            side: Side::Server,
            inner: false,
            own: start.own,
            server: (&start.host, start.port),
            protocols: &[&start.protocol],
            sessions: &start.sessions,
            only: None,
        };
        let early = Early {
            data: &start.data,
            sent: &|| ahead.show(),
        };
        let mut info = Report::new(b"");
        // Until there is an answer, no one vouches for the server.
        info.verdicts.0 = 1;
        let (opts, session) = (&start.opts, Some(start.session));
        let (early, wire) = (Some(early), start.wire);
        let client = tls::begin(opts, &peer, start.terms, session, early, wire, &mut info);
        let taken = client.as_ref().map_or(0, Client::early);
        *held(&ahead.done) = Some(Done {
            result: client
                .as_ref()
                .map_err(|error| *error)
                .map(|client| match taken {
                    // Nothing goes ahead with a session that got too old.
                    0 => -(client.ahead() as i64),
                    _ => taken as i64,
                }),
            verdict: info.verdicts.0,
            certificates: info.certificates,
            end: Instant::now(),
        });
        let mut client = client.map_err(|error| io::Error::other(error.1))?;
        if taken < start.data.len() {
            client.write_all(&start.data[taken..])?;
            client.flush()?;
        }
        self.state = State::Open(Box::new(client));
        Ok(())
    }
    fn open(&mut self) -> io::Result<&mut Client<Wire>> {
        if let State::Waits(_) = self.state {
            self.start()?;
        }
        match &mut self.state {
            State::Open(client) => Ok(client),
            _ => Err(ErrorKind::NotConnected.into()),
        }
    }
}
impl Read for Later {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.ahead.waits() {
            return Err(ErrorKind::WouldBlock.into());
        }
        self.open()?.read(buf)
    }
}
impl Write for Later {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let State::Waits(start) = &mut self.state else {
            return self.open()?.write(buf);
        };
        let room = self.ahead.room.load(Relaxed);
        let n = buf.len().min(room);
        start.data.extend(&buf[..n]);
        self.ahead.room.store(room - n, Relaxed);
        if n == room {
            self.start()?;
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.ahead.waits() {
            return Ok(());
        }
        self.open()?.flush()
    }
}
impl Stream for Later {
    fn quiet(&mut self) -> bool {
        match &mut self.state {
            State::Open(client) => client.quiet(),
            _ => false,
        }
    }
    fn waits(&mut self) -> bool {
        match &mut self.state {
            State::Open(client) => client.waits(),
            _ => false,
        }
    }
}
