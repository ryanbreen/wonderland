use super::cert::Judge;
use super::hello::*;
use super::*;
use std::io::ErrorKind::WouldBlock;

/// Certificate authorities that the user names.
pub struct Authorities(pub(super) Vec<Vec<u8>>);
impl Authorities {
    /// Read PEM or DER certificates. None when the text holds no authority.
    pub fn read(text: &[u8]) -> Option<Self> {
        let mut roots = Vec::new();
        cert::import(text, &mut roots);
        (!roots.is_empty()).then_some(Self(roots))
    }
    /// Read every certificate file in a directory. None when it holds no
    /// authority.
    pub fn directory(path: &std::path::Path) -> Option<Self> {
        cert::load(path).ok().map(Self)
    }
    /// Trust the others too.
    pub fn join(&mut self, others: Self) {
        self.0.extend(others.0);
    }
}

/// Who may vouch for the server's name.
#[derive(Clone, Copy, Default)]
pub enum Trust<'a> {
    #[default]
    System,
    /// These authorities, in place of the system's.
    Only(&'a Authorities),
    /// No one needs to. The server still proves that it has the key of the
    /// certificate it shows.
    Anyone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    Tls12,
    Tls13,
}

/// What a connection asks for and accepts.
#[derive(Clone, Copy)]
pub struct Settings<'a> {
    pub trust: Trust<'a>,
    /// The protocols to offer (RFC 7301), the preferred one first.
    pub protocols: &'a [&'a [u8]],
    /// Shown when the server asks for a certificate.
    pub identity: Option<&'a Identity>,
    pub oldest: Version,
    pub newest: Version,
    /// The suites, the groups, and the signature schemes to offer and to
    /// accept, as in `names`. An empty list is all of them.
    pub suites: &'a [u16],
    pub groups: &'a [u16],
    pub schemes: &'a [u16],
}
/// Whether one of the lists in the settings has this code.
pub(super) fn allows(list: &[u16], code: u16) -> bool {
    list.is_empty() || list.contains(&code)
}
impl Default for Settings<'_> {
    fn default() -> Self {
        Self {
            trust: Trust::System,
            protocols: &[],
            identity: None,
            oldest: Version::Tls12,
            newest: Version::Tls13,
            suites: &[],
            groups: &[],
            schemes: &[],
        }
    }
}

/// Blocking transport. A truncated stream is an error, including EOF
/// without an authenticated close_notify. Each direction has its own keys.
pub struct Client<S: Read + Write> {
    stream: S,
    tx: Traffic,
    rx: Traffic,
    version: Version,
    protocol: Option<Vec<u8>>,
    key: Vec<u8>,
    /// What arrived of the next record.
    raw: Vec<u8>,
    pending: io::Cursor<Vec<u8>>,
    post: Vec<u8>,
    closed: bool,
    failed: bool,
}
/// The most records in a row that can carry no data.
const IDLE: usize = 1000;

impl<S: Read + Write> Client<S> {
    pub fn connect(mut stream: S, host: &[u8], settings: &Settings) -> io::Result<Self> {
        // macOS answers for itself, and elsewhere files name the authorities.
        #[cfg(not(target_os = "macos"))]
        let system;
        let judge = match settings.trust {
            #[cfg(target_os = "macos")]
            Trust::System => Judge::System,
            #[cfg(not(target_os = "macos"))]
            Trust::System => {
                system = cert::anchors()?;
                Judge::Roots(&system)
            }
            Trust::Only(named) => Judge::Roots(&named.0),
            Trust::Anyone => Judge::Anyone,
        };
        let secrets = Secrets::new()?;
        let offer = Offer {
            host,
            protocols: settings.protocols,
            modern: settings.newest == Version::Tls13,
            older: settings.oldest == Version::Tls12,
            settings,
            session: random()?,
            parameters: None,
        };
        let own_random = random()?;
        let mut hs = Handshake {
            log: offer.message(&secrets, &own_random)?,
            ..Handshake::default()
        };
        plain(&mut stream, &hs.log)?;
        let mut hello = hs.next(&mut stream, None, 2)?;
        let reply = Reply::parse(&hello[4..])?;
        if !allows(settings.suites, reply.suite) {
            return Err(invalid("the server chose a suite that was not offered"));
        }
        if !reply.modern() {
            if !offer.older {
                return Err(invalid("the server has no TLS 1.3"));
            }
            // RFC 8446 section 4.1.3: a server with TLS 1.3 says so here, so
            // no one in between can take the newer version away.
            let mark = &reply.random[24..];
            if offer.modern && (mark == b"DOWNGRD\x01" || mark == b"DOWNGRD\x00") {
                return Err(invalid("someone lowered the TLS version"));
            }
            let raw = hello.clone();
            hs.log.extend(raw);
            let both = (&reply, &own_random);
            let agreed =
                older::handshake(&mut stream, &mut hs, both, &secrets, host, settings, judge)?;
            let older::Agreed {
                tx,
                rx,
                protocol,
                key,
            } = agreed;
            let mut client = Self::new(stream, tx, rx, Version::Tls12, protocol);
            client.key = key;
            return Ok(client);
        }
        ensure(offer.modern && hs.pending.is_empty())?;
        // The compatibility mode's record comes before the second flight.
        let change = [20, 3, 3, 0, 1, 1];
        let mut promised = None;
        if reply.retries() {
            let retry = retry_request(&reply, &offer.session)?;
            ensure(retry.group.is_none_or(|g| allows(settings.groups, g)))?;
            let again = hello_again(&hs.log, &retry, &secrets)?;
            stream.write_all(&change)?;
            plain(&mut stream, &again)?;
            hs.log = retried(retry.suite.bits, &hs.log, &hello, &again);
            promised = Some((retry.suite, retry.group));
            hello = hs.next(&mut stream, None, 2)?;
            ensure(hs.pending.is_empty())?;
        }
        let reply = Reply::parse(&hello[4..])?;
        let (suite, group, key) = server_hello(&reply, &offer.session)?;
        ensure(kept(promised, suite, group, settings))?;
        let shared = secrets.shared(group, key)?;
        hs.log.extend(&hello);
        let mut keys = Schedule::new(suite, &shared, &hs.log);

        let protocol = Self::extensions(&mut stream, &mut hs, &mut keys, settings.protocols)?;
        let mut certs = hs.next_one_of(&mut stream, Some(&mut keys.server), &[11, 13])?;
        let mut requested = None;
        if certs[0] == 13 {
            requested = Some(request(&certs[4..])?);
            hs.log.extend(certs);
            certs = hs.next(&mut stream, Some(&mut keys.server), 11)?;
        }
        let chain = certificates(&certs[4..])?;
        hs.log.extend(certs);
        let verify = hs.next(&mut stream, Some(&mut keys.server), 15)?;
        let past = (suite.bits, &hs.log[..]);
        let key = proven(&verify[4..], &chain, host, settings, judge, past)?;
        hs.log.extend(&verify);
        let finished = hs.next(&mut stream, Some(&mut keys.server), 20)?;
        ensure(hs.pending.is_empty() && ct_eq(&finished[4..], &keys.server.finished(&hs.log)))?;
        hs.log.extend(finished);
        let (tx, rx) = keys.application(&hs.log);

        let start = hs.log.len();
        respond(&mut hs.log, requested, settings.identity, &keys.client)?;
        let mut out = Vec::new();
        if promised.is_none() {
            out.extend(change);
        }
        for part in hs.log[start..].chunks(16384) {
            keys.client.send(&mut out, 22, part)?;
        }
        stream.write_all(&out)?;
        stream.flush()?;
        let mut client = Self::new(stream, tx, rx, Version::Tls13, protocol);
        client.key = key;
        Ok(client)
    }
    pub(super) fn new(
        stream: S,
        tx: Traffic,
        rx: Traffic,
        version: Version,
        protocol: Option<Vec<u8>>,
    ) -> Self {
        Self {
            stream,
            tx,
            rx,
            version,
            protocol,
            key: Vec::new(),
            raw: Vec::new(),
            pending: io::Cursor::default(),
            post: Vec::new(),
            closed: false,
            failed: false,
        }
    }
    /// Read EncryptedExtensions, and return the protocol it chose.
    fn extensions(
        stream: &mut S,
        hs: &mut Handshake,
        keys: &mut Schedule,
        offered: &[&[u8]],
    ) -> io::Result<Option<Vec<u8>>> {
        let ee = hs.next(stream, Some(&mut keys.server), 8)?;
        let mut body = &ee[4..];
        let mut ext = vector(&mut body, 2)?;
        ensure(body.is_empty())?;
        let mut seen = Vec::new();
        let mut protocol = None;
        while !ext.is_empty() {
            let kind = number(&mut ext, 2)?;
            let mut value = vector(&mut ext, 2)?;
            ensure(!seen.contains(&kind))?;
            seen.push(kind);
            match kind {
                0 if value.is_empty() => {}
                10 => {
                    codes(&mut value)?;
                    ensure(value.is_empty())?;
                }
                16 => protocol = Some(chosen(value, offered)?),
                _ => return Err(invalid("unexpected encrypted extension")),
            }
        }
        hs.log.extend(&ee);
        Ok(protocol)
    }
    pub fn version(&self) -> Version {
        self.version
    }
    /// The public key of the server's certificate, as the DER of its
    /// SubjectPublicKeyInfo (RFC 5280 section 4.1).
    pub fn public_key(&self) -> &[u8] {
        &self.key
    }
    /// The protocol that the server chose from those offered, if any.
    pub fn protocol(&self) -> Option<&[u8]> {
        self.protocol.as_deref()
    }
    /// Whether decrypted data waits to be read.
    pub fn buffered(&self) -> bool {
        (self.pending.position() as usize) < self.pending.get_ref().len()
    }
    pub fn get_ref(&self) -> &S {
        &self.stream
    }
    /// Whether nothing waits that a next request would take for its reply:
    /// no data, no part of a record, and no end. The stream must not block
    /// now, and what else came, such as a session ticket, is handled.
    pub fn quiet(&mut self) -> bool {
        let waits = self.read(&mut [0]).is_err_and(|e| e.kind() == WouldBlock);
        waits && self.raw.is_empty()
    }
    /// Read up to the end of the next record. After WouldBlock, another call
    /// goes on from there.
    fn arrive(&mut self) -> io::Result<()> {
        loop {
            let size = match self.raw[..] {
                [_, _, _, high, low, ..] => {
                    // Nothing waits for the rest of a record that is no good.
                    ensure(self.rx.fits(&self.raw))?;
                    5 + usize::from(u16::from_be_bytes([high, low]))
                }
                _ => 5,
            };
            let left = size - self.raw.len();
            if left == 0 {
                return Ok(());
            }
            let mut part = (&mut self.stream).take(left as u64);
            if part.read_to_end(&mut self.raw)? < left {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
    fn refill(&mut self) -> io::Result<()> {
        let raw = std::mem::take(&mut self.raw);
        let (kind, data) = self.rx.recv(&mut &raw[..], false)?;
        match kind {
            22 if !data.is_empty() => {
                self.post.extend(data);
                while let Some(n) = complete(&self.post)? {
                    match (self.version, self.post[0]) {
                        // HelloRequest. This client declines to renegotiate
                        // (RFC 5246 section 7.2.2).
                        (Version::Tls12, 0) if n == 4 => {
                            self.tx.send(&mut self.stream, 21, &[1, 100])?;
                        }
                        // NewSessionTicket. This client never resumes a session.
                        (Version::Tls13, 4) => {}
                        (Version::Tls13, 24)
                            if n == self.post.len() && n == 5 && self.post[4] <= 1 =>
                        {
                            self.rx.update();
                            if self.post[4] == 1 {
                                self.update()?;
                            }
                        }
                        _ => return Err(invalid("unexpected post-handshake message")),
                    }
                    self.post.drain(..n);
                }
            }
            23 if self.post.is_empty() => self.pending = io::Cursor::new(data),
            21 if self.post.is_empty() => match data[..] {
                [1 | 2, 0] => self.closed = true,
                // user_canceled, which a close follows, and a refusal to
                // renegotiate, which this client never asks for.
                [1, 90 | 100] => {}
                _ => return Err(alert(&data)),
            },
            _ => return Err(invalid("unexpected TLS record")),
        }
        Ok(())
    }
    /// Tell the server that new keys follow, and change to them.
    fn update(&mut self) -> io::Result<()> {
        self.tx.send(&mut self.stream, 22, &message(24, &[0]))?;
        self.tx.update();
        Ok(())
    }
}

impl<S: Read + Write> Drop for Client<S> {
    /// Say that no more data follows, so the server can tell this end from a
    /// connection that someone cut (RFC 8446 section 6.1).
    fn drop(&mut self) {
        if !self.failed {
            let _ = self.tx.send(&mut self.stream, 21, &[1, 0]);
        }
    }
}

/// Whether a server keeps to what it said in a retry, and to what this client
/// offered.
pub(super) fn kept(
    promised: Option<(Suite, Option<u16>)>,
    suite: Suite,
    group: u16,
    settings: &Settings,
) -> bool {
    let fits = match promised {
        // Section 4.2.8: the group that has a share now.
        Some((kept, Some(only))) => kept == suite && only == group,
        Some((kept, None)) => kept == suite && group != P384,
        None => group != P384 && allows(settings.suites, suite.id),
    };
    fits && allows(settings.groups, group)
}
/// Check the body of a server's CertificateVerify, which signs the messages
/// before it, and return the public key of its certificate. `past` is those
/// messages and the bits of the hash.
pub(super) fn proven(
    mut body: &[u8],
    chain: &[Vec<u8>],
    host: &[u8],
    settings: &Settings,
    judge: Judge,
    past: (usize, &[u8]),
) -> io::Result<Vec<u8>> {
    let scheme = number(&mut body, 2)? as u16;
    ensure(matches!(scheme, 0x403 | 0x503 | 0x804..=0x806))?;
    ensure(allows(settings.schemes, scheme))?;
    let signature = vector(&mut body, 2)?;
    ensure(body.is_empty())?;
    let proof = cert::Proof {
        modern: true,
        scheme,
        message: &signed("server", past.0, past.1),
        signature,
    };
    cert::verify(chain, host, judge, &proof)?;
    Ok(cert::public_key_info(chain))
}
/// Add the client's last messages to the log: the certificate that the server
/// asked for, if it did, and Finished.
pub(super) fn respond(
    log: &mut Vec<u8>,
    requested: Option<Vec<u8>>,
    identity: Option<&Identity>,
    keys: &Traffic,
) -> io::Result<()> {
    if let Some(schemes) = requested {
        let signer = identity.and_then(|own| Some((own, own.scheme(&schemes, true)?)));
        let list = signer.map(|(own, _)| &own.chain[..]).unwrap_or_default();
        let list: Vec<u8> = list
            .iter()
            .flat_map(|der| [sized(3, der), vec![0, 0]].concat())
            .collect();
        log.extend(message(11, &[vec![0], sized(3, &list)].concat()));
        if let Some((own, scheme)) = signer {
            let signature = own.sign(scheme, &signed("client", keys.suite.bits, log))?;
            log.extend(message(15, &extension(scheme, &signature)));
        }
    }
    log.extend(message(20, &keys.finished(log)));
    Ok(())
}

/// The signature schemes of a TLS 1.3 CertificateRequest, which has an empty
/// context here (RFC 8446 section 4.3.2).
pub(super) fn request(mut body: &[u8]) -> io::Result<Vec<u8>> {
    ensure(vector(&mut body, 1)?.is_empty())?;
    let mut extensions = vector(&mut body, 2)?;
    ensure(body.is_empty())?;
    let mut schemes = None;
    while !extensions.is_empty() {
        let kind = number(&mut extensions, 2)?;
        let mut data = vector(&mut extensions, 2)?;
        if kind == 13 {
            let list = codes(&mut data)?;
            ensure(schemes.is_none() && data.is_empty())?;
            schemes = Some(list.to_vec());
        }
    }
    schemes.ok_or_else(|| invalid("a certificate request without signature schemes"))
}

impl<S: Read + Write> Read for Client<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        ensure(!self.failed)?;
        let mut idle = 0;
        while !out.is_empty() && !self.closed && !self.buffered() {
            idle += 1;
            ensure(idle <= IDLE)?;
            let arrived = self.arrive();
            // A pause does no harm, as the part that arrived is kept.
            self.failed = !arrived.as_ref().is_err_and(|e| e.kind() == WouldBlock);
            arrived?;
            self.refill()?;
            self.failed = false;
        }
        self.pending.read(out)
    }
}
impl<S: Read + Write> Write for Client<S> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        ensure(!self.failed && !self.closed)?;
        let n = data.len().min(16384);
        if n > 0 {
            self.failed = true;
            if self.tx.worn() && self.version == Version::Tls13 {
                self.update()?;
            }
            self.tx.send(&mut self.stream, 23, &data[..n])?;
            self.failed = false;
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
