//! The connection of a protocol that talks in lines, such as SMTP. It can turn
//! to TLS on the way, and it can serve several transfers.
use super::{
    body::PIECE,
    connect::{self, Connection, Place, Reached, Wire},
    door::Ways,
    message, meter,
    options::Options,
    output::FULL,
    route, sasl, tls, trace,
    transfer::{held, sending, transport, Counted, Try, LARGE, TIME},
    Error, Result,
};
use bu_http::{
    url::{decode, Url},
    Paced,
};
use std::{
    cell::Cell,
    io::{self, Read, Write},
    time::{Duration, Instant},
};

/// The most bytes of one line from a server, as in the reference.
const LONGEST: usize = 64 << 10;
/// The most connections that wait for another transfer.
const MOST: usize = 5;
/// The longest wait for one line from a server, as in the reference.
const PATIENCE: Duration = Duration::from_secs(120);

pub(crate) const WEIRD: Error = (8, "Weird server reply");
pub(crate) const URL: Error = (3, "URL using bad/illegal format or missing URL");

/// Which transfers can share a connection: those to one place with the same
/// protocol, login, and options about both.
struct Key {
    name: &'static str,
    place: Place,
    login: Option<(Vec<u8>, Vec<u8>)>,
    options: Vec<crate::options::Given>,
    /// The logins that options such as --digest leave.
    ways: Option<Ways>,
    /// Whether the login had all that the options say. A server that a redirect
    /// names gets no token, and no transfer to one uses a login with it.
    whole: bool,
    tls: Upgrade,
}
/// What takes the bytes of a body. See `Talk::stream`.
type Taker<'a> = dyn FnMut(&[u8], &mut Vec<u8>) -> Option<usize> + 'a;
/// Whether a connection without TLS gets some.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Upgrade {
    No,
    /// If the server can.
    Try,
    Must,
}
impl Upgrade {
    /// As in the reference, --ssl-reqd counts before --ssl, and --ssl before
    /// --ftp-ssl-control, whatever their order.
    pub(crate) fn read(opts: &Options) -> Self {
        if opts.has("ssl-reqd") {
            Self::Must
        } else if opts.has("ssl") {
            Self::Try
        } else if opts.has("ftp-ssl-control") {
            Self::Must
        } else {
            Self::No
        }
    }
}
const SHAPE: &[&str] = &[
    "login-options",
    "oauth2-bearer",
    "sasl-authzid",
    "sasl-ir",
    "service-name",
];
impl Key {
    /// Whether a connection with this key serves a transfer with another one.
    /// The other options about TLS count only if the transfer asks for TLS. One
    /// that does not ask can use a connection with TLS, so that its login does
    /// not go over a new one in the clear.
    fn serves(&self, other: &Self, secure: bool) -> bool {
        let fits = match other.tls {
            Upgrade::No => self.place.bare_eq(&other.place),
            // The reference takes any connection without TLS here, even if the
            // server has TLS. This one asked for it before.
            Upgrade::Try => self.place == other.place && (secure || self.tls == other.tls),
            Upgrade::Must => self.place == other.place && secure,
        };
        fits && self.name == other.name
            && self.login == other.login
            && self.options == other.options
            && self.ways == other.ways
            && self.whole == other.whole
    }
}

pub(crate) struct Talk {
    /// None only while TLS starts, and after that failed.
    wire: Option<Wire>,
    pub(crate) connection: Connection,
    /// Room for what came from the server, how much of it is read, and where it ends.
    ahead: Vec<u8>,
    at: usize,
    end: usize,
    key: Key,
    /// NTLM logged the connection in at a proxy. As in the reference, no other
    /// transfer uses it then.
    bound: bool,
    pub(crate) id: u64,
    host: String,
    pub(crate) secure: bool,
    /// Whether another transfer used the connection before.
    pub(crate) old: bool,
    /// What the server gets when no transfer needs the connection any more.
    pub(crate) farewell: Vec<u8>,
    /// What a protocol keeps from one transfer to the next.
    pub(crate) flags: u32,
    /// How many commands went out, for IMAP.
    pub(crate) count: u32,
    /// The mailbox that is open there, and its UIDVALIDITY.
    pub(crate) folder: Option<(Vec<u8>, Option<Vec<u8>>)>,
}
impl Drop for Talk {
    fn drop(&mut self) {
        if let Some(wire) = self.wire.as_mut().filter(|_| !self.farewell.is_empty()) {
            let _ = wire.write_all(&self.farewell).and_then(|()| wire.flush());
        }
    }
}

/// A part of a URL or of -X without its escapes. No byte of it can end the
/// line of a command.
pub(crate) fn clean(text: &[u8]) -> Result<Vec<u8>> {
    let text = decode(text);
    match text.iter().any(|b| *b < b' ') {
        true => Err(URL),
        false => Ok(text),
    }
}
/// Write a line of a server that is a part of the output.
pub(crate) fn pass(this: &mut Try, line: &[u8]) -> Result<()> {
    trace::got(line);
    meter::got(line.len());
    let count = Cell::new(this.info.size);
    let written = Counted::new(&mut *this.sink, this.opts, &count).write_all(line);
    this.info.size = count.get();
    written.map_err(|error| told(this, error))
}
/// Why a part of the output did not go out.
pub(crate) fn told(this: &mut Try, error: io::Error) -> Error {
    let error = this.sink.cause(transport(error));
    if error.0 == LARGE.0 || error.0 == TIME.0 && error != TIME {
        trace::info(error.1);
    }
    error
}
/// Why nothing more came. That a transfer was too slow is told now, as the end of the connection
/// comes next.
pub(crate) fn unheard(error: io::Error) -> Error {
    let error = connect::failure(error);
    if error.0 == TIME.0 && error != TIME {
        trace::info(error.1);
    }
    error
}

/// Say what went wrong now, because the end of the connection comes next.
pub(crate) fn failed(code: u8, text: String) -> Error {
    trace::info(&text);
    message(code, text)
}

impl Talk {
    /// A connection to the server of a URL: one that waits, or a new one. With
    /// `secure`, TLS comes first.
    pub(crate) fn open(
        this: &mut Try,
        url: &Url,
        name: &'static str,
        secure: bool,
    ) -> Result<Self> {
        let opts = this.opts;
        let path = route::through(opts, url, name)?;
        this.info.proxied = !path.proxies.is_empty();
        // For a directory, --anyauth asks for SASL. The other protocols have it without that.
        let any: &[&str] = match name {
            "ldap" | "ldaps" => &["anyauth"],
            _ => &[],
        };
        let key = Key {
            name,
            place: Place::new(opts, url, path, !this.away)?,
            login: this.login(url)?,
            options: opts.uses(SHAPE).chain(opts.uses(any)).collect(),
            ways: sasl::ways(opts),
            whole: this.trusted() || !opts.has("oauth2-bearer"),
            tls: if secure {
                Upgrade::Must
            } else {
                Upgrade::read(opts)
            },
        };
        let mut waiting = this.pool.1.iter();
        let serves = |talk: &Self| !talk.bound && talk.key.serves(&key, talk.secure);
        let kept = waiting.rposition(serves);
        if let Some(mut talk) = kept.map(|at| this.pool.1.remove(at)) {
            if talk.fit() {
                trace::connection(talk.id);
                trace::info(&format!(
                    "Re-using existing {name}: connection with host {}",
                    talk.host
                ));
                talk.old = true;
                talk.settle(this);
                talk.begin(this);
                return Ok(talk);
            }
            talk.farewell.clear();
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
        super::ftp::tunneled(opts, &this.job.plan.dump, &head)?;
        let Reached {
            mut wire,
            connection,
            name: host,
            bound,
            ..
        } = reached?;
        connect::introduce(opts, connection.ends(), &mut wire)?;
        let mut talk = Self {
            wire: Some(wire),
            connection,
            ahead: Vec::new(),
            end: 0,
            at: 0,
            key,
            bound,
            id,
            host: String::from_utf8_lossy(&host).into_owned(),
            secure: false,
            old: false,
            farewell: Vec::new(),
            flags: 0,
            count: 0,
            folder: None,
        };
        if secure {
            talk.protect(this, url)?;
            this.info.secure = this.info.start.elapsed();
        }
        talk.settle(this);
        talk.greet();
        Ok(talk)
    }
    fn greet(&self) {
        let (address, port) = &self.connection.remote;
        let address = String::from_utf8_lossy(address);
        let host = &self.host;
        trace::info(&format!("Connected to {host} ({address}) port {port}"));
    }
    fn settle(&self, this: &mut Try) {
        this.info.connection = Some(self.id);
        this.info.reached = true;
        if !this.away {
            this.info.version = "0";
        }
        // None of these has a method, but %{method} names one.
        this.info.method = match (this.opts.get("request"), this.body) {
            (Some(own), _) => own,
            _ if this.opts.has("head") => b"HEAD",
            (None, Some(_)) if this.put => b"PUT",
            (None, Some(_)) => b"POST",
            _ => b"GET",
        }
        .to_vec();
        (this.info.remote, this.info.local) = self.connection.ends();
    }
    /// The server knows the user now, so the time limit for connecting ends,
    /// and that for the transfer counts.
    pub(crate) fn begin(&self, this: &Try) {
        self.connection.settle(this.opts, this.deadline);
    }
    /// When the time is up, which until `begin` is that for connecting.
    pub(crate) fn limit(&self) -> Option<Instant> {
        self.connection.deadline.get()
    }
    /// Whether the connection can serve another transfer, as far as this side
    /// can tell. A server that has something to say ends it.
    fn fit(&mut self) -> bool {
        let wire = &mut self.wire;
        let quiet = || wire.as_mut().is_some_and(|wire| wire.quiet());
        self.at == self.end && self.connection.idle(quiet)
    }
    /// Turn to TLS. Bytes that came before it are not under its protection, so
    /// the server must not have sent any after it agreed.
    pub(crate) fn upgrade(&mut self, this: &mut Try, url: &Url) -> Result<()> {
        self.protect(this, url).inspect_err(|error| {
            if *error != WEIRD && *error != TIME {
                trace::info(error.1);
            }
        })?;
        this.info.secure = this.info.start.elapsed();
        self.greet();
        Ok(())
    }
    fn protect(&mut self, this: &mut Try, url: &Url) -> Result<()> {
        if self.at < self.end {
            return Err(WEIRD);
        }
        let wire = self.wire.take().ok_or(WEIRD)?;
        let mut proxies = self.key.place.path.proxies.iter();
        let peer = tls::Peer {
            side: tls::Side::Server,
            inner: proxies.any(|proxy| proxy.secure),
            own: !this.away,
            server: (&url.host, url.port),
            // TLS names no protocol for these.
            protocols: &[],
            sessions: &this.shared.sessions,
            only: None,
        };
        let client = tls::secure(this.opts, &peer, wire, this.info)?;
        self.wire = Some(Box::new(client));
        self.secure = true;
        Ok(())
    }
    /// The end of a transfer. The connection waits for the next one.
    pub(crate) fn leave(self, this: &mut Try) {
        meter::last();
        trace::info(&format!(
            "Connection #{} to host {} left intact",
            self.id, self.host
        ));
        if this.pool.1.len() == MOST {
            this.pool.1.remove(0);
        }
        this.pool.1.push(self);
        this.info.ended = true;
    }
    /// The end of a transfer whose protocol serves no other one with the same
    /// connection.
    pub(crate) fn close(&self, this: &mut Try) {
        trace::info(&format!("shutting down connection #{}", self.id));
        this.info.ended = true;
    }
    /// The same for one with this result.
    pub(crate) fn end(self, this: &mut Try, result: Result<()>) -> Result<()> {
        match result {
            Ok(()) => {
                self.close(this);
                meter::last();
                this.sink.finish()
            }
            Err(error) => Err(self.fail(this, error)),
        }
    }
    /// End the connection after an error. One that took too long has a text
    /// with numbers, which comes later. Only a server that knows the user by
    /// now hears a farewell.
    pub(crate) fn fail(mut self, this: &mut Try, error: Error) -> Error {
        if error.0 == TIME.0 {
            self.farewell.clear();
        }
        if error == TIME {
            return error;
        }
        let word = if self.farewell.is_empty() {
            "closing"
        } else {
            "shutting down"
        };
        trace::info(&format!("{word} connection #{}", self.id));
        this.info.ended = true;
        error
    }

    /// Get more bytes, or None at the end of the connection.
    pub(crate) fn more(&mut self) -> io::Result<Option<usize>> {
        const PIECE: usize = 16 << 10;
        if self.ahead.is_empty() {
            self.ahead = vec![0; 4 * PIECE];
        }
        if self.at > 0 {
            self.ahead.copy_within(self.at..self.end, 0);
            self.end -= self.at;
            self.at = 0;
        }
        if self.ahead.len() < self.end + PIECE {
            self.ahead.resize(self.end + 4 * PIECE, 0);
        }
        let wire = self.wire.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let read = loop {
            match wire.read(&mut self.ahead[self.end..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                other => break other,
            }
        };
        self.end += *read.as_ref().unwrap_or(&0);
        read.map(|n| Some(n).filter(|n| *n > 0))
    }
    /// The same with what is there now. If that is nothing, the error is
    /// WouldBlock.
    pub(crate) fn there(&mut self) -> io::Result<Option<usize>> {
        self.connection.glance(true);
        let found = self.more();
        self.connection.glance(false);
        found
    }
    /// What came and is not read yet.
    pub(crate) fn waiting(&self) -> &[u8] {
        &self.ahead[self.at..self.end]
    }
    pub(crate) fn consume(&mut self, count: usize) {
        self.at = self.end.min(self.at + count);
    }
    /// A line with its end. The trace and the file of -D get it too.
    pub(crate) fn line(&mut self, this: &mut Try) -> Result<Vec<u8>> {
        let soon = Instant::now() + PATIENCE;
        let end = self.connection.until(Some(soon));
        if end.is_some_and(|end| end <= soon) {
            self.connection.until(end);
        }
        let line = self.heard(this);
        self.connection.until(end);
        line.map_err(|error| match end {
            Some(end) if end <= soon => error,
            _ if error == TIME => failed(TIME.0, "server response timeout".into()),
            _ => error,
        })
    }
    fn heard(&mut self, this: &mut Try) -> Result<Vec<u8>> {
        let mut seen = 0;
        loop {
            let waiting = self.waiting();
            if let Some(end) = waiting[seen..].iter().position(|b| *b == b'\n') {
                let line = waiting[..=seen + end].to_vec();
                self.consume(line.len());
                if line.len() > LONGEST {
                    return Err((100, "A value or data field grew larger than allowed"));
                }
                self.tell(this, &line)?;
                return Ok(line);
            }
            seen = waiting.len();
            if seen > LONGEST {
                return Err((100, "A value or data field grew larger than allowed"));
            }
            match self.more() {
                Ok(Some(_)) => {}
                // The reference shows the last error of the system, which is
                // left from connecting when the server only went away.
                Ok(None) => return Err(unanswered(115)),
                Err(error) => {
                    let late = matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    );
                    return Err(match error.raw_os_error().filter(|_| !late) {
                        Some(code) => unanswered(code),
                        None => unheard(error),
                    });
                }
            }
        }
    }
    fn tell(&self, this: &mut Try, line: &[u8]) -> Result<()> {
        if let Some(file) = &mut *held(&this.job.plan.dump) {
            file.write_all(line).map_err(|_| FULL)?;
        }
        trace::answered(line);
        Ok(())
    }
    /// Send a command. Its text comes from the user, so nothing in it can end
    /// the line early.
    pub(crate) fn say(&mut self, line: &[u8]) -> Result<()> {
        if line.iter().any(|b| matches!(b, 0 | b'\r' | b'\n')) {
            return Err(URL);
        }
        let line = [line, b"\r\n"].concat();
        trace::asked(&line);
        self.give(&line).map_err(sending)
    }
    /// Send bytes as they are.
    pub(crate) fn give(&mut self, bytes: &[u8]) -> io::Result<()> {
        let wire = self.wire.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        wire.write_all(bytes).and_then(|()| wire.flush())
    }
    /// Send a body. `next` gives a part of it at a time, and nothing at its end.
    pub(crate) fn upload(
        &mut self,
        this: &mut Try,
        mut next: impl FnMut(&mut Vec<u8>) -> io::Result<()>,
    ) -> Result<()> {
        let wire = self.wire.as_mut().ok_or(WEIRD)?;
        let mut paced =
            Paced::new(wire, this.opts.size("limit-rate"), this.deadline).since(this.info.start);
        let mut count = 0;
        let mut part = Vec::new();
        loop {
            part.clear();
            next(&mut part).map_err(sending)?;
            if part.is_empty() {
                break;
            }
            for piece in part.chunks(PIECE) {
                paced.write_all(piece).map_err(sending)?;
                trace::sent(piece);
                meter::sent(piece.len());
                count += piece.len() as u64;
                this.info.uploaded = count;
                this.info.asked = count;
            }
            // The server hears of each part, as the next one can take a while.
            paced.flush().map_err(sending)?;
        }
        paced.flush().map_err(transport)?;
        trace::info(&match count {
            0 => "Request completely sent off".into(),
            _ => format!("upload completely sent off: {count} bytes"),
        });
        Ok(())
    }
    /// Take a body. `read` gets the bytes that came, adds what they mean to the
    /// output, and tells the trace. At the end of the body, it gives how many of
    /// the bytes belong to it. The result is false if the connection ended first.
    pub(crate) fn stream(&mut self, this: &mut Try, read: &mut Taker) -> Result<bool> {
        let opts = this.opts;
        let written = Cell::new(0);
        let counted = Counted::new(&mut *this.sink, opts, &written);
        let mut paced = Paced::new(counted, opts.size("limit-rate"), this.deadline)
            .since(this.info.start)
            .whole();
        let mut text = Vec::new();
        let result = loop {
            if self.at == self.end {
                match self.more() {
                    Ok(Some(_)) => {}
                    Ok(None) => break Ok(false),
                    Err(error) => break Err(error),
                }
            }
            text.clear();
            let end = read(self.waiting(), &mut text);
            let taken = end.unwrap_or(self.waiting().len());
            self.consume(taken);
            meter::got(text.len());
            if let Err(error) = paced.write_all(&text) {
                break Err(error);
            }
            if end.is_some() {
                break Ok(true);
            }
        };
        this.info.size = written.get();
        result.map_err(|error| told(this, error))
    }
    /// Take all that comes until the server ends the connection.
    pub(crate) fn rest(&mut self, this: &mut Try) -> Result<()> {
        this.sink.begins();
        self.stream(this, &mut |bytes, out| {
            trace::got(bytes);
            out.extend(bytes);
            None
        })?;
        // The words of the reference for that.
        trace::info("abort upload");
        trace::got(b"");
        Ok(())
    }
    /// Take a body of this many bytes.
    pub(crate) fn body(&mut self, this: &mut Try, size: u64) -> Result<()> {
        meter::expect(Some(size));
        this.info.expected = Some(size);
        this.sink.begins();
        let mut left = size;
        if left == 0 {
            return Ok(());
        }
        // The reference tells how much came along with the reply before it.
        let along = !self.waiting().is_empty();
        let mut early = None;
        let whole = self.stream(this, &mut |bytes, out| {
            let count = usize::try_from(left).map_or(bytes.len(), |left| left.min(bytes.len()));
            trace::got(&bytes[..count]);
            out.extend(&bytes[..count]);
            left -= count as u64;
            early.get_or_insert((count, left));
            (left == 0).then_some(count)
        })?;
        if let Some((count, left)) = early.filter(|_| along) {
            let text = format!("Written {count} bytes, {left} bytes are left for transfer");
            trace::info(&text);
        }
        match whole {
            true => Ok(()),
            false => {
                trace::info("abort upload");
                let text = format!("end of response with {left} bytes missing");
                Err(failed(18, text))
            }
        }
    }
}
fn unanswered(code: i32) -> Error {
    failed(56, format!("response reading failed (errno: {code})"))
}
