//! Loopback-only test peer for bcapture, breplay, and Breenix's own runner,
//! btest. The identity is
//! deliberately public and self-signed. Never put this in a trust store.
use super::exchange::{Secrets, X25519};
use super::hello::*;
use super::wait::now;
use super::*;
use std::{net::TcpStream, sync::Mutex, time::Instant};

pub mod quic;
mod staple;
pub use staple::Staple;

pub(super) fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
pub(super) fn der(tag: u8, fields: &[&[u8]]) -> Vec<u8> {
    let body = fields.concat();
    let mut out = vec![tag];
    match body.len() {
        0..=127 => out.push(body.len() as u8),
        128..=255 => out.extend([129, body.len() as u8]),
        size @ 256..=0xffff => {
            out.push(130);
            out.extend((size as u16).to_be_bytes())
        }
        size => {
            out.push(131);
            out.extend(&(size as u32).to_be_bytes()[1..])
        }
    }
    out.extend(body);
    out
}
const GX: &str = "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296";
const GY: &str = "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";
// The fixture's P-256 public point is the generator itself. With the
// public test scalars d=k=1, r=Gx and s=(digest+r) mod n (FIPS 186-5).
fn proof(input: &[u8]) -> Vec<u8> {
    let r = bytes(GX);
    let n = bytes("00ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551");
    let mut s = vec![0u8; 33];
    let mut carry = 0;
    for (i, (a, b)) in r.iter().zip(hash(256, input)).enumerate().rev() {
        let sum = u16::from(*a) + u16::from(b) + carry;
        s[i + 1] = sum as u8;
        carry = sum >> 8;
    }
    s[0] = carry as u8;
    if s >= n {
        let mut borrow = 0;
        for (a, b) in s.iter_mut().zip(n).rev() {
            let d = i16::from(*a) - i16::from(b) - borrow;
            *a = d as u8;
            borrow = i16::from(d < 0);
        }
    }
    while s.len() > 1 && s[0] == 0 && s[1] < 128 {
        s.remove(0);
    }
    der(48, &[&der(2, &[&r]), &der(2, &[&s])])
}
/// A certificate for the loopback host.
pub fn identity() -> Vec<u8> {
    let address = std::net::Ipv4Addr::LOCALHOST.octets();
    made(
        &bytes("300c310a300806035504030c0154"),
        &[&der(0x82, &[b"localhost"]), &der(0x87, &[&address])],
    )
}
/// The host whose certificate has names that try to add lines to the output of
/// a client, and that certificate.
const FORGER: &[u8] = b"forger.test";
fn forged() -> Vec<u8> {
    let part = |oid: &str, text: &[u8]| {
        let pair = [&bytes(oid)[..], &der(12, &[text])];
        der(49, &[&der(48, &pair)])
    };
    let name = [
        part("060355040a", b"a\n*  SSL certificate verify ok."),
        part("0603550403", b"b\x1b[1m\r'\x7f\xc2\x9b"),
    ];
    made(
        &der(48, &[&name.concat()]),
        &[&der(0x81, &[b"c\nSubject:CN = forger.test"])],
    )
}
/// The host whose certificate has an issuer, and a key only for key agreement, and
/// both certificates. tests/data/generate.sh made them.
const CHAIN: &[u8] = b"chain.test";
fn chain() -> Vec<u8> {
    let text = include_bytes!("../tests/data/chain.pem");
    let end = b"-----END CERTIFICATE-----\n";
    let ends = text.windows(end.len()).enumerate();
    let mut ends = ends.filter(|(_, part)| part == end);
    let second = ends.nth(1).map_or(0, |(at, _)| at + end.len());
    text[..second].to_vec()
}
/// A certificate with one name for subject and issuer, and more names, signed
/// with its own key.
pub(super) fn made(name: &[u8], names: &[&[u8]]) -> Vec<u8> {
    let alg = bytes("300a06082a8648ce3d040302");
    let dates = der(48, &[b"\x17\r200101000000Z", b"\x17\r491231235959Z"]);
    let pubkey = der(3, &[&[0, 4], &bytes(GX), &bytes(GY)]);
    let spki = der(
        48,
        &[
            &bytes("301306072a8648ce3d020106082a8648ce3d030107"),
            &pubkey,
        ],
    );
    // A CA certificate, so a client can name it with --cacert (RFC 5280 sections
    // 4.2.1.6 and 4.2.1.9).
    let names = der(48, names);
    let extensions = der(
        48,
        &[
            &der(
                48,
                &[&bytes("0603551d130101ff"), &der(4, &[&bytes("30030101ff")])],
            ),
            &der(48, &[&bytes("0603551d11"), &der(4, &[&names])]),
        ],
    );
    let tbs = der(
        48,
        &[
            &bytes("a003020102020101"),
            &alg,
            name,
            &dates,
            name,
            &spki,
            &der(0xa3, &[&extensions]),
        ],
    );
    der(48, &[&tbs, &alg, &der(3, &[&[0], &proof(&tbs)])])
}
/// The key of `identity`, which is the number one (RFC 5915).
pub fn key() -> Vec<u8> {
    let mut scalar = [0; 32];
    scalar[31] = 1;
    let curve = bytes("06082a8648ce3d030107");
    der(
        48,
        &[&[2, 1, 1], &der(4, &[&scalar]), &der(0xa0, &[&curve])],
    )
}

/// A certificate like `identity`, with an RSA key, for the clients of TLS 1.2 that
/// want one. tests/data/generate.sh made it.
pub(crate) fn rsa() -> io::Result<Identity> {
    let text = include_bytes!("../tests/data/site.pem");
    Identity::read(text, text).map_err(io::Error::other)
}

/// The login that a server knows. It answers to the name TRAP with a group that
/// no client should take.
pub const LOGIN: (&[u8], &[u8]) = (b"user", b"secret");
const TRAP: &[u8] = b"trap";

/// What a fixture server chooses.
#[derive(Clone, Copy)]
pub struct Site<'a> {
    pub newest: Version,
    /// The first of these that the client offers.
    pub protocols: &'a [&'a [u8]],
    /// Ask for a certificate, which the client can decline to send.
    pub asks: bool,
    /// Ask for the first message again, with a cookie of this size.
    pub cookie: Option<usize>,
    /// The only group to accept, or the first one that has a share.
    pub(crate) group: Option<u16>,
    pub(crate) suite: Option<u16>,
    /// Know the extended master secret, and the HMAC over what is encrypted.
    pub extended: bool,
    pub(crate) ending: Option<[u8; 8]>,
    pub(crate) identity: Option<&'a Identity>,
    /// Let clients take their sessions up again.
    pub keep: Option<&'a Keep>,
    /// The bytes that a client may send ahead of such a handshake, and whether
    /// the server keeps to that.
    pub early: u32,
    pub takes: bool,
    /// What to say about the certificate to a client that asks.
    pub staple: Option<Staple>,
}
/// What a server remembers of its connections.
#[derive(Default)]
pub struct Keep(Mutex<Vec<Session>>);
impl Keep {
    /// Remember a session, whose name `make` gets.
    fn add(&self, make: impl FnOnce(Vec<u8>) -> io::Result<Session>) -> io::Result<()> {
        let mut list = self.0.lock().unwrap();
        let mut name = vec![9; 32];
        name[0] = list.len() as u8;
        list.push(make(name)?);
        Ok(())
    }
    fn find(&self, version: Version, name: &[u8]) -> Option<Session> {
        let list = self.0.lock().unwrap();
        let mut own = list.iter().filter(|s| s.version == version);
        own.find(|s| s.name == name).cloned()
    }
}
impl Default for Site<'_> {
    fn default() -> Self {
        Self {
            newest: Version::Tls13,
            protocols: &[],
            asks: false,
            cookie: None,
            group: None,
            suite: None,
            extended: true,
            ending: None,
            identity: None,
            keep: None,
            early: 0,
            takes: true,
            staple: None,
        }
    }
}

#[derive(Default)]
struct Offer {
    /// The last byte of the version, and those of an extension, if there is one.
    minor: u8,
    minors: Vec<u8>,
    random: Vec<u8>,
    session: Vec<u8>,
    suites: Vec<u8>,
    modern: bool,
    extended: bool,
    /// The host that it asks for, with what is before the name (RFC 6066).
    host: Vec<u8>,
    /// The name for a login.
    name: Option<Vec<u8>>,
    /// Whether it knows the points of curves.
    points: bool,
    /// Whether it wants the HMAC of CBC over what is encrypted.
    outside: bool,
    protocols: Vec<Vec<u8>>,
    schemes: Vec<u8>,
    groups: Vec<u16>,
    shares: Vec<(u16, Vec<u8>)>,
    cookie: Vec<u8>,
    /// The name of the ticket, and whether data follows.
    ticket: Option<Vec<u8>>,
    early: bool,
    /// The transport parameters of QUIC.
    parameters: Vec<u8>,
    /// Whether the client wants the status of the certificate.
    status: bool,
    /// The whole message except for a cookie extension and the key shares.
    rest: Vec<u8>,
}
fn offer(mut body: &[u8]) -> io::Result<Offer> {
    let mut offer = Offer::default();
    let whole = body;
    offer.minor = take(&mut body, 2)?[1];
    offer.random = take(&mut body, 32)?.to_vec();
    offer.session = vector(&mut body, 1)?.to_vec();
    offer.suites = vector(&mut body, 2)?.to_vec();
    vector(&mut body, 1)?;
    offer.rest = whole[..whole.len() - body.len()].to_vec();
    let mut ext = vector(&mut body, 2)?;
    while !ext.is_empty() {
        let kind = number(&mut ext, 2)?;
        let mut val = vector(&mut ext, 2)?;
        if !matches!(kind, 41 | 42 | 44 | 51) {
            offer.rest.extend(extension(kind as u16, val));
        }
        match kind {
            0 => offer.host = val.to_vec(),
            10 => {
                let groups = codes(&mut val)?.chunks_exact(2);
                offer.groups = groups.map(|g| u16::from_be_bytes([g[0], g[1]])).collect();
            }
            5 => offer.status = val.starts_with(&[1]),
            13 => offer.schemes = codes(&mut val)?.to_vec(),
            16 => {
                let mut list = vector(&mut val, 2)?;
                while !list.is_empty() {
                    offer.protocols.push(vector(&mut list, 1)?.to_vec());
                }
            }
            11 => offer.points = true,
            12 => offer.name = Some(vector(&mut val, 1)?.to_vec()),
            22 => offer.outside = true,
            23 => offer.extended = true,
            41 => {
                let mut list = vector(&mut val, 2)?;
                offer.ticket = Some(vector(&mut list, 2)?.to_vec());
            }
            42 => offer.early = true,
            43 => {
                let versions = vector(&mut val, 1)?.chunks_exact(2);
                offer.minors = versions.map(|v| v[1]).collect();
                offer.modern = offer.minors.contains(&4);
            }
            44 => offer.cookie = vector(&mut val, 2)?.to_vec(),
            0x39 => offer.parameters = val.to_vec(),
            51 => {
                let mut shares = vector(&mut val, 2)?;
                while !shares.is_empty() {
                    let group = number(&mut shares, 2)? as u16;
                    let key = vector(&mut shares, 2)?.to_vec();
                    offer.shares.push((group, key));
                }
            }
            _ => {}
        }
    }
    Ok(offer)
}
impl Offer {
    fn suite(&self, site: &Site, choices: impl IntoIterator<Item = Suite>) -> io::Result<Suite> {
        let offered = |id: u16| self.suites.chunks_exact(2).any(|s| s == id.to_be_bytes());
        let wanted = |suite: &Suite| site.suite.is_none_or(|id| id == suite.id);
        let suite = choices.into_iter().find(|s| offered(s.id) && wanted(s));
        suite.ok_or_else(|| invalid("no suite in common"))
    }
    /// Whether it takes this version, which is one up to 1.2.
    fn takes(&self, version: Version) -> bool {
        match self.minors[..] {
            [] => version.minor() <= self.minor,
            _ => self.minors.contains(&version.minor()),
        }
    }
    fn protocol(&self, site: &Site) -> Option<Vec<u8>> {
        let mut own = site.protocols.iter().map(|p| p.to_vec());
        own.find(|p| self.protocols.contains(p))
    }
}
fn hello(random: &[u8], session: &[u8], suite: Suite, ext: &[u8]) -> Vec<u8> {
    let mut hello = vec![3, suite.version.minor()];
    hello.extend(random);
    hello.extend(sized(1, session));
    hello.extend(suite.id.to_be_bytes());
    hello.push(0);
    hello.extend(sized(2, ext));
    message(2, &hello)
}
/// The signatures that it takes from a client.
fn schemes() -> Vec<u8> {
    SCHEMES.iter().flat_map(|own| own.to_be_bytes()).collect()
}
/// The CertificateStatus of RFC 6066 section 8.
fn staple(site: &Site, client: &Offer) -> Option<Vec<u8>> {
    let staple = site.staple.filter(|_| client.status)?;
    Some([vec![1], sized(3, &staple.answer())].concat())
}
fn alpn(protocol: &Option<Vec<u8>>) -> Vec<u8> {
    let list = |name: &Vec<u8>| extension(16, &sized(2, &sized(1, name)));
    protocol.as_ref().map(list).unwrap_or_default()
}

/// A stream that tells whether this host has its other end, which is all that
/// the fixture talks to.
pub trait Local: Read + Write {
    fn local(&self) -> io::Result<bool>;
}
impl Local for TcpStream {
    fn local(&self) -> io::Result<bool> {
        Ok(self.peer_addr()?.ip().is_loopback())
    }
}
impl<S: Local> Local for Server<S> {
    fn local(&self) -> io::Result<bool> {
        self.stream.local()
    }
}

/// The server's end of a connection.
pub struct Server<S = TcpStream> {
    stream: S,
    tx: Traffic,
    rx: Traffic,
    pending: io::Cursor<Vec<u8>>,
    closed: bool,
    group: u16,
    pub version: Version,
    pub protocol: Option<Vec<u8>>,
    /// Whether the client showed a certificate and proved that it has the key.
    pub known: bool,
    /// Whether the client took up an earlier session, and how many bytes it sent
    /// ahead of the handshake that the server took.
    pub resumed: bool,
    pub ahead: usize,
}
impl<S: Read + Write> Server<S> {
    /// Write a record for each part, or more for a long one, all at once.
    pub fn write_records(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        let mut out = Vec::new();
        for part in parts.iter().flat_map(|part| part.chunks(16384)) {
            self.tx.send(&mut out, 23, part)?;
        }
        self.stream.write_all(&out)
    }
    /// End the data as RFC 8446 section 6.1 asks.
    pub fn close(mut self) -> io::Result<()> {
        self.tx.send(&mut self.stream, 21, &[1, 0])
    }
}
impl<S: Read + Write> Read for Server<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while !self.closed && self.pending.position() as usize == self.pending.get_ref().len() {
            match now(self.rx.recv(&mut self.stream, false))? {
                (23, data) => self.pending = io::Cursor::new(data),
                (21, data) if data == [1, 0] => self.closed = true,
                (21, data) => return Err(alert(&data)),
                _ => return Err(invalid("unexpected record")),
            }
        }
        self.pending.read(out)
    }
}
impl<S: Read + Write> Write for Server<S> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(16384);
        self.tx.send(&mut self.stream, 23, &data[..n])?;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// Read the client's proof that it has the key of its certificate. The issuers
/// that it shows stand in the order of RFC 5246 section 7.4.2.
fn known(chain: &[Vec<u8>], by: Version, body: &[u8], message: &[u8]) -> io::Result<()> {
    let mut line = chain.to_vec();
    cert::line_up(&mut line);
    ensure(line == chain)?;
    let mut body = body;
    if by < Version::Tls12 {
        let signature = vector(&mut body, 2)?;
        ensure(body.is_empty())?;
        let curved = cert::group(chain).is_some();
        return cert::proven_of_old(chain, curved, message, signature);
    }
    let scheme = number(&mut body, 2)? as u16;
    let proof = cert::Proof {
        modern: by == Version::Tls13,
        scheme,
        message,
        signature: vector(&mut body, 2)?,
    };
    ensure(body.is_empty())?;
    cert::proven(chain, &proof)
}

/// Answer one handshake.
pub fn accept<S: Local>(mut stream: S, site: &Site) -> io::Result<Server<S>> {
    ensure(stream.local()?)?;
    let mut hs = Handshake::default();
    hs.log = now(hs.next(&mut stream, None, 1))?;
    let mut client = offer(&hs.log[4..])?;
    let own = match &client.host[..] {
        host if host.ends_with(FORGER) => forged(),
        host if host.ends_with(CHAIN) => chain(),
        _ => identity(),
    };
    let own = Identity::read(&own, &key()).map_err(io::Error::other)?;
    let own = site.identity.unwrap_or(&own);
    ensure(client.cookie.is_empty())?;
    if site.newest <= Version::Tls12 || !client.modern {
        return accept_older(stream, site, own, hs, client);
    }
    let suite = client.suite(site, [AES].into_iter().chain(MODERN))?;
    let mut ahead = client.early;
    let version = extension(43, &[3, 4]);
    let missing = |group: &u16| client.shares.iter().all(|(g, _)| g != group);
    let group = site.group.filter(missing);
    if site.cookie.is_some() || group.is_some() {
        let cookie: Vec<u8> = (0..site.cookie.unwrap_or(0)).map(|i| i as u8).collect();
        let mut ext = version.clone();
        if !cookie.is_empty() {
            ext.extend(extension(44, &sized(2, &cookie)));
        }
        if let Some(group) = group {
            ext.extend(extension(51, &group.to_be_bytes()));
        }
        let retry = hello(&RETRY, &client.session, suite, &ext);
        plain(&mut stream, 3, &retry)?;
        stream.write_all(&[20, 3, 3, 0, 1, 1])?;
        // Early data comes before the answer, and no longer counts.
        while std::mem::take(&mut ahead) {
            let (header, data) = now(frame(&mut stream, |_| ()))?;
            match header[0] {
                20 | 23 => ahead = true,
                _ => hs.pending.extend(data),
            }
        }
        let again = now(hs.next(&mut stream, None, 1))?;
        let first = client;
        ensure(first.ticket.is_some() || !first.early)?;
        client = offer(&again[4..])?;
        // Nothing else may be new (section 4.1.2).
        ensure(client.cookie == cookie && client.rest == first.rest)?;
        ensure(!client.early)?;
        ensure(client.shares == first.shares || group.is_some() && client.shares.len() == 1)?;
        hs.log = retried(suite.bits, &hs.log, &retry, &again);
    }
    let kept = client.ticket.as_ref().zip(site.keep);
    let kept = kept.and_then(|(name, keep)| keep.find(Version::Tls13, name));
    let kept = kept.filter(|kept| kept.suite == suite);
    if let Some(kept) = &kept {
        // The binder comes last, and stands for all that is before it.
        let mut own = hs.log.clone();
        session::bind(&mut own, &[], suite.bits, &kept.secret);
        ensure(ct_eq(&own, &hs.log))?;
    }
    let choice = |group: &u16| client.shares.iter().find(|(g, _)| g == group);
    let share = [site.group, Some(X25519)];
    let share = share.iter().flatten().find_map(choice);
    let share = share.or(client.shares.first());
    let (group, peer) = share.ok_or_else(|| invalid("no key share"))?;
    let (half, shared) = exchange::answer(*group, peer)?;
    let mut ext = version;
    ext.extend(extension(51, &extension(*group, &half)));
    if kept.is_some() {
        ext.extend(extension(41, &[0, 0]));
    }
    let taken = ahead && site.takes && kept.is_some() && client.early;
    let early = kept.as_ref().filter(|_| taken).map(|kept| {
        let secret = session::early(suite.bits, &kept.secret);
        Traffic::new(suite, derive(suite.bits, &secret, b"c e traffic", &hs.log))
    });
    let reply = hello(&random::<32>()?, &client.session, suite, &ext);
    plain(&mut stream, 3, &reply)?;
    hs.log.extend(reply);
    let secret = kept.as_ref().map(|kept| &kept.secret[..]);
    let mut keys = Schedule::new(suite, secret, &shared, &hs.log);
    let start = hs.log.len();
    let protocol = client.protocol(site);
    let mut ext = alpn(&protocol);
    if taken {
        ext.extend(extension(42, &[]));
    }
    hs.log.extend(message(8, &sized(2, &ext)));
    let resumed = kept.is_some();
    if site.asks && !resumed {
        let schemes = extension(13, &sized(2, &schemes()));
        hs.log
            .extend(message(13, &[vec![0], sized(2, &schemes)].concat()));
    }
    if !resumed {
        let mut chain = Vec::new();
        for raw in &own.chain {
            let staple = staple(site, &client).filter(|_| chain.is_empty());
            let staple = staple.map(|staple| extension(5, &staple));
            chain.extend(sized(3, raw));
            chain.extend(sized(2, &staple.unwrap_or_default()));
        }
        hs.log
            .extend(message(11, &[vec![0], sized(3, &chain)].concat()));
        let scheme = own.scheme(&client.schemes, true);
        let scheme = scheme.ok_or_else(|| invalid("no signature scheme in common"))?;
        let signature = own.sign(scheme, &signed("server", suite.bits, &hs.log))?;
        hs.log.extend(message(15, &extension(scheme, &signature)));
    }
    hs.log.extend(message(20, &keys.server.finished(&hs.log)));
    // Exercise reassembly across a record boundary inside Certificate.
    keys.server
        .send(&mut stream, 22, &hs.log[start..start + 32])?;
    keys.server.send(&mut stream, 22, &hs.log[start + 32..])?;
    let (rx, mut tx) = keys.application(&hs.log);
    let mut data = Vec::new();
    if let Some(mut early) = early {
        loop {
            match now(early.recv(&mut stream, true))? {
                (23, part) => data.extend(part),
                (22, end) if end == [5, 0, 0, 0] => break hs.log.extend(end),
                _ => return Err(invalid("unexpected early record")),
            }
        }
    } else if ahead {
        // Pass over what these keys do not open (section 4.2.10).
        loop {
            let (header, body) = now(frame(&mut stream, |_| ()))?;
            let raw = [&header[..], &body].concat();
            let secret = keys.client.secret.clone().unwrap_or_default();
            let opens = || now(Traffic::new(suite, secret).recv(&mut &raw[..], true)).is_ok();
            if header[0] == 23 && opens() {
                break hs.pending = now(keys.client.recv(&mut &raw[..], true))?.1;
            }
        }
    }
    let mut proven = false;
    if site.asks && !resumed {
        let cert = now(hs.next(&mut stream, Some(&mut keys.client), 11))?;
        let Shown { chain, .. } = Shown::modern(&cert[4..], false)?;
        hs.log.extend(cert);
        if !chain.is_empty() {
            let verify = now(hs.next(&mut stream, Some(&mut keys.client), 15))?;
            let text = signed("client", suite.bits, &hs.log);
            known(&chain, Version::Tls13, &verify[4..], &text)?;
            hs.log.extend(verify);
            proven = true;
        }
    }
    let finish = now(hs.next(&mut stream, Some(&mut keys.client), 20))?;
    ensure(ct_eq(&finish[4..], &keys.client.finished(&hs.log)))?;
    hs.log.extend(finish);
    if let Some(keep) = site.keep {
        let secret = keys.resumption(&hs.log);
        let bits = suite.bits;
        keep.add(|name| {
            let mut ticket = vec![0, 0, 1, 0, 9, 8, 7, 6];
            ticket.extend(sized(1, &name[..2]));
            ticket.extend(sized(2, &name));
            let early = extension(42, &site.early.to_be_bytes());
            ticket.extend(sized(2, if site.early > 0 { &early } else { &[] }));
            tx.send(&mut stream, 22, &message(4, &ticket))?;
            let make = |nonce: &[u8]| label(bits, &secret, b"resumption", nonce, bits / 8);
            let base = blank(Version::Tls13, suite);
            let session = Session::ticket(&ticket, make, &base)?;
            session.ok_or_else(|| invalid("a ticket without life"))
        })?;
    }
    Ok(Server {
        stream,
        tx,
        rx,
        ahead: data.len(),
        pending: io::Cursor::new(data),
        closed: false,
        resumed,
        group: *group,
        version: Version::Tls13,
        protocol,
        known: proven,
    })
}

/// A session that a server lets a client keep.
pub fn session() -> Session {
    blank(Version::Tls12, OLDER[0])
}
pub(crate) fn blank(version: Version, suite: Suite) -> Session {
    Session {
        version,
        suite,
        group: X25519,
        secret: Vec::new(),
        name: Vec::new(),
        mask: 0,
        life: std::time::Duration::from_secs(300),
        since: Instant::now(),
        past: Default::default(),
        ticket: Vec::new(),
        early: 0,
        extended: true,
        protocol: None,
        chain: Vec::new(),
    }
}

/// The suite for a certificate, and the scheme to sign with.
fn older_suite(site: &Site, own: &Identity, client: &Offer) -> io::Result<(Suite, u16)> {
    let version = site.newest.min(Version::Tls12);
    let scheme = match version {
        // These leave no choice, which this only tells the kind of the key by.
        Version::Tls10 | Version::Tls11 => cert::group(&own.chain).map_or(0x401, |_| 0x403),
        _ => {
            let scheme = own.scheme(&client.schemes, false);
            scheme.ok_or_else(|| invalid("no signature scheme in common"))?
        }
    };
    let curved = cert::curved(scheme);
    let mut fits: Vec<_> = OLDER.iter().filter_map(|own| own.under(version)).collect();
    fits.retain(|suite| {
        let login = matches!(suite.by, By::Password | By::PasswordRsa);
        (suite.by == By::Ecdsa) == curved && (client.name.is_some() || !login)
    });
    Ok((client.suite(site, fits)?, scheme))
}
fn accept_older<S: Local>(
    mut stream: S,
    site: &Site,
    own: &Identity,
    mut hs: Handshake,
    client: Offer,
) -> io::Result<Server<S>> {
    let version = site.newest.min(Version::Tls12);
    if !client.takes(version) {
        // protocol_version
        stream.write_all(&[21, 3, 1, 0, 2, 2, 70])?;
        return Err(invalid("no version in common"));
    }
    hs.version = version;
    let (old, minor) = (version < Version::Tls12, version.minor());
    let spare = rsa()?;
    let mut own = own;
    let mut choice = older_suite(site, own, &client);
    if choice.is_err() && site.identity.is_none() {
        own = &spare;
        choice = older_suite(site, own, &client);
    }
    let (suite, scheme) = choice?;
    let login = matches!(suite.by, By::Password | By::PasswordRsa);
    let name = client.name.as_deref().filter(|_| login).unwrap_or(LOGIN.0);
    if name != LOGIN.0 && name != TRAP {
        // unknown_psk_identity (RFC 5054 section 2.5.1.3)
        stream.write_all(&[21, 3, 3, 0, 2, 2, 115])?;
        return Err(invalid("unknown name"));
    }
    let protocol = client.protocol(site);
    let extended = site.extended && client.extended;
    let mut random = random::<32>()?;
    if let Some(ending) = site.ending {
        random[24..].copy_from_slice(&ending);
    }
    let mut ext = extension(0xff01, &[0]);
    if client.points {
        ext.extend(extension(11, &[1, 0]));
    }
    // A site without the one lacks the other too.
    let outside = site.extended && client.outside && suite.mac > 0;
    if outside {
        ext.extend(extension(22, &[]));
    }
    if extended {
        ext.extend(extension(23, &[]));
    }
    ext.extend(alpn(&protocol));
    let start = hs.log.len();
    let kept = site.keep;
    let kept = kept.and_then(|keep| keep.find(version, &client.session));
    if let Some(kept) = kept.filter(|kept| kept.suite == suite && kept.extended == extended) {
        hs.log.extend(hello(&random, &kept.name, suite, &ext));
        plain(&mut stream, minor, &hs.log[start..])?;
        let randoms = [&random[..], &client.random].concat();
        let (mut rx, mut tx) = Traffic::older(suite, &kept.secret, &randoms, outside);
        let own = older::finished(suite.bits, &kept.secret, "server", &hs.log);
        stream.write_all(&[20, 3, minor, 0, 1, 1])?;
        let own = message(20, &own);
        tx.send(&mut stream, 22, &own)?;
        hs.log.extend(own);
        let (header, data) = now(frame(&mut stream, |_| ()))?;
        ensure(header[0] == 20 && data == [1])?;
        let finish = now(hs.next(&mut stream, Some(&mut rx), 20))?;
        let want = older::finished(suite.bits, &kept.secret, "client", &hs.log);
        ensure(ct_eq(&finish[4..], &want))?;
        return Ok(Server {
            stream,
            tx,
            rx,
            pending: io::Cursor::default(),
            closed: false,
            resumed: true,
            ahead: 0,
            group: 0,
            version,
            protocol,
            known: false,
        });
    }
    let mut session = Vec::new();
    if let Some(keep) = site.keep {
        keep.add(|name| {
            session.clone_from(&name);
            let base = blank(version, suite);
            Ok(Session {
                name,
                extended,
                ..base
            })
        })?;
    }
    let staple = staple(site, &client);
    if staple.is_some() {
        ext.extend(extension(5, &[]));
    }
    hs.log.extend(hello(&random, &session, suite, &ext));
    let chain: Vec<u8> = own.chain.iter().flat_map(|raw| sized(3, raw)).collect();
    if suite.by != By::Password {
        hs.log.extend(message(11, &sized(3, &chain)));
    }
    if let Some(staple) = staple.filter(|_| suite.by != By::Password) {
        hs.log.extend(message(22, &staple));
    }
    let first = client.groups.first().copied();
    let first = first.filter(|_| !client.groups.contains(&X25519));
    let mut group = site.group.or(first).unwrap_or(X25519);
    let secrets = Secrets::new(&[group])?;
    let field = dh::Secret::named(2048)?;
    let mut prime = bytes(srp::Host::SMALL);
    let secret = super::random()?;
    let host = login.then(|| srp::Host::new(&prime, LOGIN, secret));
    let mut exchange = match (suite.by, &host) {
        (_, Some(host)) => {
            if name == TRAP {
                prime[127] ^= 2;
            }
            let group = [sized(2, &prime), sized(2, &[2])].concat();
            [group, sized(1, &srp::Host::SALT), sized(2, &host.public)].concat()
        }
        (By::Field, _) => {
            let [modulus, base] = field.field();
            [modulus, base, &field.public()]
                .map(|own| sized(2, own))
                .concat()
        }
        _ => {
            let own = sized(1, &secrets.public(group)?);
            [&[3], &group.to_be_bytes()[..], &own].concat()
        }
    };
    if suite.by != By::Rsa {
        let text = [&client.random[..], &random, &exchange].concat();
        if suite.by != By::Password {
            exchange.extend(match old {
                true => sized(2, &own.sign_of_old(&text)?),
                false => extension(scheme, &own.sign(scheme, &text)?),
            });
        }
        hs.log.extend(message(12, &exchange));
    }
    let asks = site.asks && suite.by != By::Password;
    if asks {
        let mut ask = vec![2, 64, 1];
        if !old {
            ask.extend(sized(2, &schemes()));
        }
        ask.extend([0, 0]);
        hs.log.extend(message(13, &ask));
    }
    hs.log.extend(message(14, &[]));
    plain(&mut stream, minor, &hs.log[start..])?;

    let mut chain = Vec::new();
    if asks {
        let cert = now(hs.next(&mut stream, None, 11))?;
        chain = Shown::read(&cert[4..], false, false)?.chain;
        hs.log.extend(cert);
    }
    let exchange = now(hs.next(&mut stream, None, 16))?;
    let mut body = &exchange[4..];
    let shared = match (suite.by, &host) {
        (_, Some(host)) => host.shared(&prime, vector(&mut body, 2)?),
        (By::Rsa, _) => own.opened(vector(&mut body, 2)?),
        (By::Field, _) => field.shared(vector(&mut body, 2)?).map(premaster::bare),
        _ => Some(secrets.shared(group, vector(&mut body, 1)?)?),
    };
    let shared = shared.ok_or_else(|| invalid("no secret from the client"))?;
    ensure(
        body.is_empty()
            && (suite.by != By::Rsa || shared.len() == 48 && shared[..2] == [3, client.minor]),
    )?;
    if login || matches!(suite.by, By::Rsa | By::Field) {
        group = 0;
    }
    hs.log.extend(&exchange);
    let bits = suite.bits;
    let log = extended.then_some(&hs.log[..]);
    let master = older::master(bits, &shared, log, &client.random, &random);
    if !chain.is_empty() {
        let verify = now(hs.next(&mut stream, None, 15))?;
        known(&chain, version, &verify[4..], &hs.log)?;
        hs.log.extend(verify);
    }
    let randoms = [&random[..], &client.random].concat();
    let (mut rx, mut tx) = Traffic::older(suite, &master, &randoms, outside);
    let (header, data) = now(frame(&mut stream, |_| ()))?;
    ensure(header[0] == 20 && data == [1])?;
    let finish = now(hs.next(&mut stream, Some(&mut rx), 20))?;
    let want = older::finished(bits, &master, "client", &hs.log);
    ensure(ct_eq(&finish[4..], &want))?;
    hs.log.extend(finish);
    stream.write_all(&[20, 3, minor, 0, 1, 1])?;
    if let Some(keep) = site.keep {
        let mut list = keep.0.lock().unwrap();
        let mut own = list.iter_mut().filter(|own| own.name == session);
        own.next().unwrap().secret.clone_from(&master);
    }
    let finish = older::finished(bits, &master, "server", &hs.log);
    tx.send(&mut stream, 22, &message(20, &finish))?;
    Ok(Server {
        stream,
        tx,
        rx,
        pending: io::Cursor::default(),
        closed: false,
        resumed: false,
        ahead: 0,
        group,
        version,
        protocol,
        known: !chain.is_empty(),
    })
}

/// Answer one request with an X25519 key share.
pub fn serve(stream: TcpStream) -> io::Result<()> {
    answer(accept(stream, &Site::default())?).map(drop)
}
/// Ask for the first message again with a cookie of `size` bytes, as a
/// server without state does, and then select secp256r1 if the client sent
/// such a share. Returns the selected group. The change_cipher_spec record
/// of the compatibility mode is sent too (RFC 8446 appendix D.4).
pub fn serve_retry(stream: TcpStream, size: usize) -> io::Result<u16> {
    let site = Site {
        cookie: Some(size),
        ..Site::default()
    };
    answer(accept(stream, &site)?)
}
fn answer(mut server: Server) -> io::Result<u16> {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        server.read_exact(&mut byte)?;
        ensure(request.len() < 8192)?;
        request.extend(byte);
    }
    ensure(request.starts_with(b"GET /secure HTTP/1."))?;
    server.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 4\r\n\r\ntls\n")?;
    let group = server.group;
    server.close()?;
    Ok(group)
}

#[cfg(test)]
mod tests {
    use super::exchange::{P256, P384};
    use super::*;
    use std::{
        future::Future,
        net::{Ipv4Addr, TcpListener},
        sync::Arc,
    };

    /// Fetch the answer of a site. Returns what the client agreed to, and
    /// the server's end of it.
    fn fetch(site: Site, settings: Settings) -> io::Result<(Version, Option<Vec<u8>>, u16, bool)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let socket = TcpStream::connect(listener.local_addr()?)?;
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let server = accept(listener.accept()?.0, &site)?;
                let known = server.known;
                io::Result::Ok((answer(server)?, known))
            });
            let settings = Settings {
                trust: Trust::Anyone,
                ..settings
            };
            let mut client = Client::connect(socket, b"127.0.0.1", &settings)?;
            client.write_all(b"GET /secure HTTP/1.1\r\n\r\n")?;
            let mut response = Vec::new();
            client.read_to_end(&mut response)?;
            assert!(response.ends_with(b"tls\n"));
            let (group, known) = worker.join().unwrap()?;
            let protocol = client.protocol().map(<[u8]>::to_vec);
            Ok((client.version(), protocol, group, known))
        })
    }

    #[test]
    fn a_server_can_ask_again() {
        // The longer cookie pushes the second ClientHello past one record,
        // and the last groups have no share until the server asks for one.
        for (cookie, group, want) in [
            (Some(32), None, X25519),
            (Some(20_000), None, X25519),
            (Some(32), Some(P384), P384),
            (None, Some(P384), P384),
            (None, Some(P256), P256),
        ] {
            let site = Site {
                cookie,
                group,
                asks: true,
                ..Site::default()
            };
            let (_, _, chosen, known) = fetch(site, Settings::default()).unwrap();
            assert_eq!((chosen, known), (want, false));
        }
    }

    #[test]
    fn every_suite_in_each_version() {
        let rsa = cert::tests::rsa_identity();
        let modern = MODERN.map(|suite| (suite.id, Version::Tls13, false));
        let known = |by| !matches!(by, By::Ecdsa | By::Password);
        let older = [Version::Tls12, Version::Tls11, Version::Tls10].map(|version| {
            let own = OLDER.iter().filter_map(move |suite| suite.under(version));
            own.map(move |suite| (suite.id, version, known(suite.by)))
        });
        let all: Vec<_> = MODERN.iter().chain(&OLDER).map(|suite| suite.id).collect();
        for (id, version, rsa_key) in modern.into_iter().chain(older.into_iter().flatten()) {
            // Half of them go without the extensions of the hello.
            let extended = (id ^ version as u16) & 1 == 0;
            let site = Site {
                newest: version,
                suite: Some(id),
                protocols: &[b"one", b"two"],
                asks: extended,
                extended,
                identity: rsa_key.then_some(&rsa),
                ..Site::default()
            };
            let settings = Settings {
                protocols: &[b"three", b"two"],
                identity: rsa_key.then_some(&rsa),
                login: Some(LOGIN),
                oldest: Version::Tls10,
                suites: &all,
                ..Settings::default()
            };
            let (got, protocol, _, known) = fetch(site, settings).unwrap();
            assert_eq!((got, protocol), (version, Some(b"two".to_vec())), "{id:x}");
            assert_eq!(known, extended && rsa_key, "{id:x}");
        }
    }

    /// What `Settings::extended` and `Settings::outside` ask for has to be there,
    /// but not in a version or a suite that is safe without it.
    #[test]
    fn older_servers_lack_what_the_user_asks_for() {
        for (id, version, extended, outside, wrong) in [
            (0xc02b, Version::Tls12, true, false, Some(Fault::Extended)),
            (0xc02b, Version::Tls12, false, true, None),
            (0xc009, Version::Tls12, true, true, Some(Fault::Outside)),
            (0xc009, Version::Tls12, false, false, None),
            (0x1301, Version::Tls13, true, true, None),
        ] {
            for has in [true, false] {
                let site = Site {
                    newest: version,
                    suite: Some(id),
                    extended: has,
                    ..Site::default()
                };
                let settings = Settings {
                    extended,
                    outside,
                    ..Settings::default()
                };
                let found = fetch(site, settings).err();
                let found = found.and_then(|error| Fault::of(&error));
                let wrong = wrong.filter(|_| !has);
                assert_eq!(found, wrong, "{id:x} {extended} {outside} {has}");
            }
        }
    }

    /// Without a usable group, TLS 1.2 is left with the exchanges that have none.
    #[test]
    fn no_group_at_all() {
        let rsa = cert::tests::rsa_identity();
        let site = Site {
            identity: Some(&rsa),
            ..Site::default()
        };
        let older = Settings {
            groups: &[0],
            newest: Version::Tls12,
            ..Settings::default()
        };
        for (suite, works) in [(0x2f, true), (0x33, true), (0xc013, false)] {
            let site = Site {
                suite: Some(suite),
                ..site
            };
            assert_eq!(fetch(site, older).is_ok(), works, "{suite:x}");
        }
        let newest = Version::Tls13;
        assert!(fetch(site, Settings { newest, ..older }).is_err());
    }

    /// A login needs the right name and password, in a known group. Without one,
    /// a server cannot choose a suite that has no certificate.
    #[test]
    fn logins() {
        let site = Site {
            newest: Version::Tls12,
            ..Site::default()
        };
        let suites = &[0xc020];
        for (login, want) in [
            (Some(LOGIN), None),
            (Some((LOGIN.0, &b"other"[..])), Some(20)),
            (Some((b"nobody", LOGIN.1)), Some(115)),
            (Some((TRAP, LOGIN.1)), Some(71)),
            (None, Some(80)),
        ] {
            let settings = Settings {
                login,
                suites,
                ..Settings::default()
            };
            let got = fetch(site, settings).err();
            assert_eq!(got.is_some(), want.is_some(), "{want:?} {got:?}");
        }
        // A server that chooses it anyway.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let worker = std::thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            let mut hs = Handshake::default();
            now(hs.next(&mut stream, None, 1)).unwrap();
            let suite = *OLDER.iter().find(|suite| suite.id == 0xc020).unwrap();
            let own = hello(&[7; 32], &[], suite, &extension(0xff01, &[0]));
            plain(&mut stream, 3, &own).unwrap();
            // The alert: illegal parameter.
            assert_eq!(now(frame(&mut stream, |_| ())).unwrap().1, [2, 47]);
        });
        let settings = Settings {
            trust: Trust::Anyone,
            ..Settings::default()
        };
        assert!(Client::connect(socket, b"127.0.0.1", &settings).is_err());
        worker.join().unwrap();
    }

    /// A client keeps to its lists, whatever the server would like.
    #[test]
    fn lists_are_kept_to() {
        fn only<'a>(suites: &'a [u16], groups: &'a [u16], schemes: &'a [u16]) -> Settings<'a> {
            Settings {
                suites,
                groups,
                schemes,
                ..Settings::default()
            }
        }
        let site = |newest, suite, group| Site {
            newest,
            suite,
            group,
            ..Site::default()
        };
        for version in [Version::Tls13, Version::Tls12] {
            let (id, other) = match version {
                Version::Tls13 => ([0x1302], 0x1301),
                _ => ([0xc02c], 0xc02b),
            };
            let curve = Identity::read(&identity(), &key()).unwrap();
            let site = |newest, suite, group| Site {
                identity: Some(&curve),
                ..site(newest, suite, group)
            };
            // The certificate of the fixture has a key on P-256.
            let groups = [P384, P256];
            let agreed = fetch(site(version, None, Some(P384)), only(&id, &groups, &[]));
            assert_eq!(agreed.unwrap().2, P384);
            assert!(fetch(site(version, Some(other), None), only(&id, &[], &[])).is_err());
            assert!(fetch(site(version, None, None), only(&id, &[], &[0x403])).is_ok());
            // The certificate of the fixture has no RSA key.
            assert!(fetch(site(version, None, None), only(&[], &[], &[0x804])).is_err());
        }
        let asks = site(Version::Tls13, None, Some(P384));
        assert!(fetch(asks, only(&[], &[X25519, P256], &[])).is_err());
    }

    #[test]
    fn a_pin_names_one_key() {
        let (mut client, server) = {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let site = Site::default();
            let server =
                std::thread::spawn(move || accept(listener.accept().unwrap().0, &site).unwrap());
            let settings = Settings {
                trust: Trust::Anyone,
                ..Settings::default()
            };
            let client = Client::connect(socket, b"127.0.0.1", &settings).unwrap();
            (client, server.join().unwrap())
        };
        drop(server);
        let key = client.public_key().to_vec();
        assert!(client.read(&mut [0]).is_err());
        // A black-box run of curl printed this hash of the same key.
        let hash = &b"sha256//XNJS+wzokyQ2+vjM0QQJgbie5K1rn+niorfnGqyyfNM="[..];
        assert!(pin::matches(hash, &key));
        assert!(pin::matches(&[b"sha256//AAAA;", hash].concat(), &key));
        for wrong in [&b"sha256//"[..], b"sha256//AAAA", b"", b"no/such/file"] {
            assert!(!pin::matches(wrong, &key));
        }
        assert!(!pin::matches(hash, b""));
    }

    /// A stream that gives a few bytes at a time, and in between has none.
    struct Slow(TcpStream, bool);
    impl Read for Slow {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.1 = !self.1;
            if self.1 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let few = out.len().min(3);
            self.0.read(&mut out[..few])
        }
    }
    impl Write for Slow {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.write(data)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    #[test]
    fn a_handshake_can_wait_anywhere() {
        for newest in [Version::Tls13, Version::Tls12] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let served = std::thread::spawn(move || {
                let site = Site {
                    newest,
                    ..Site::default()
                };
                answer(accept(listener.accept().unwrap().0, &site).unwrap()).unwrap()
            });
            let settings = Settings {
                trust: Trust::Anyone,
                ..Settings::default()
            };
            let slow = Slow(socket, false);
            let mut greeting = std::pin::pin!(Client::begin(slow, b"127.0.0.1", &settings));
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            let mut waits = 0;
            let mut client = loop {
                match greeting.as_mut().poll(&mut context) {
                    std::task::Poll::Ready(client) => break client.unwrap(),
                    std::task::Poll::Pending => waits += 1,
                }
            };
            assert!(waits > 100);
            client.write_all(b"GET /secure HTTP/1.1\r\n\r\n").unwrap();
            let mut data = Vec::new();
            loop {
                match client.pull(&mut data, 5) {
                    Ok(0) => break,
                    Ok(count) => assert!(count <= 5),
                    Err(error) => assert_eq!(error.kind(), io::ErrorKind::WouldBlock),
                }
            }
            assert!(data.ends_with(b"\r\n\r\ntls\n"));
            served.join().unwrap();
        }
    }

    /// What waits on a connection between two requests.
    #[test]
    fn quiet_connections() {
        for newest in [Version::Tls13, Version::Tls12] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let accepted = std::thread::spawn(move || {
                let site = Site {
                    newest,
                    ..Site::default()
                };
                accept(listener.accept().unwrap().0, &site).unwrap()
            });
            let settings = Settings {
                trust: Trust::Anyone,
                ..Settings::default()
            };
            let mut client = Client::connect(socket, b"127.0.0.1", &settings).unwrap();
            let mut server = accepted.join().unwrap();
            // Look once the bytes are here, without waiting for more.
            let quiet = |client: &mut Client<TcpStream>| {
                client.get_ref().peek(&mut [0]).unwrap();
                client.get_ref().set_nonblocking(true).unwrap();
                let quiet = client.quiet();
                client.get_ref().set_nonblocking(false).unwrap();
                quiet
            };
            if newest == Version::Tls13 {
                let ticket = message(4, &[0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 1, 7, 0, 0]);
                server.tx.send(&mut server.stream, 22, &ticket).unwrap();
                assert!(quiet(&mut client));
            }
            // The start of a record is all that came of it.
            let mut record = Vec::new();
            server.tx.send(&mut record, 23, b"ab").unwrap();
            let (start, end) = record.split_at(7);
            server.stream.write_all(start).unwrap();
            assert!(!quiet(&mut client));
            server.stream.write_all(end).unwrap();
            let mut data = [0; 2];
            client.read_exact(&mut data[..1]).unwrap();
            // The other byte is decrypted, and no longer on the socket.
            client.get_ref().set_nonblocking(true).unwrap();
            assert!(!client.quiet());
            assert!(client.quiet());
            client.get_ref().set_nonblocking(false).unwrap();
            server.write_all(b"c").unwrap();
            assert!(!quiet(&mut client));
            server.close().unwrap();
            assert!(!quiet(&mut client));
        }
    }

    #[test]
    fn versions_are_kept_to() {
        let own = Identity::read(&identity(), &key()).unwrap();
        let older = Site {
            newest: Version::Tls12,
            asks: true,
            group: Some(P384),
            ..Site::default()
        };
        let known = Settings {
            identity: Some(&own),
            ..Settings::default()
        };
        assert_eq!(
            fetch(older, known).unwrap(),
            (Version::Tls12, None, P384, true)
        );
        let modern = Settings {
            oldest: Version::Tls13,
            ..known
        };
        assert!(fetch(older, modern).is_err());
        assert!(fetch(Site::default(), modern).is_ok());
        let only_older = Settings {
            newest: Version::Tls12,
            ..known
        };
        let (version, ..) = fetch(Site::default(), only_older).unwrap();
        assert_eq!(version, Version::Tls12);
        // A server with TLS 1.3 marks a reply with TLS 1.2, which is wrong
        // when the client offered both.
        for ending in [*b"DOWNGRD\x01", *b"DOWNGRD\x00"] {
            let site = Site {
                ending: Some(ending),
                ..older
            };
            assert!(fetch(site, known).is_err());
            assert!(fetch(site, only_older).is_ok());
        }
        // Weaker versions have to be asked for, and one with TLS 1.2 marks them too.
        for newest in [Version::Tls11, Version::Tls10] {
            let site = Site { newest, ..older };
            let weak = Settings {
                oldest: newest,
                ..known
            };
            for (own, why) in [(known, Fault::Alert(70)), (only_older, Fault::Version)] {
                let found = fetch(site, own).err().unwrap();
                assert_eq!(Fault::of(&found), Some(why), "{found}");
            }
            assert_eq!(fetch(site, weak).unwrap(), (newest, None, P384, true));
            let site = Site {
                ending: Some(*b"DOWNGRD\x00"),
                ..site
            };
            for newest in [Version::Tls13, Version::Tls12] {
                assert!(fetch(site, Settings { newest, ..weak }).is_err());
            }
            assert!(fetch(site, Settings { newest, ..weak }).is_ok());
        }
    }

    /// Notes the messages and the alerts of a connection.
    #[derive(Default)]
    struct Heard(std::sync::Mutex<Vec<(bool, u8)>>);
    impl Watch for Heard {
        fn piece(&self, out: bool, _: Version, piece: Piece, data: &[u8]) {
            let kind = match piece {
                Piece::Message => data[0],
                Piece::Alert => 100 + data[1],
                Piece::Change => 200,
                Piece::Header | Piece::Kind => return,
            };
            self.0.lock().unwrap().push((out, kind));
        }
    }
    #[test]
    fn steps_are_told() {
        let run = |newest| {
            let heard = Arc::new(Heard::default());
            let watch: Arc<dyn Watch> = heard.clone();
            let site = Site {
                newest,
                ..Site::default()
            };
            let settings = Settings {
                watch: Some(&watch),
                ..Settings::default()
            };
            fetch(site, settings).unwrap();
            let told = std::mem::take(&mut *heard.0.lock().unwrap());
            let side = |own: bool| {
                let told = told.iter().filter(move |(out, _)| *out == own);
                told.map(|(_, kind)| *kind).collect::<Vec<_>>()
            };
            (side(true), side(false))
        };
        // The numbers of RFC 8446 section 4, and of RFC 5246 section 7.4. A
        // server with TLS 1.2 does not have its change of keys told.
        let (out, back) = run(Version::Tls13);
        assert_eq!(out, [1, 200, 20]);
        assert_eq!(back[..5], [2, 8, 11, 15, 20]);
        let (out, back) = run(Version::Tls12);
        assert_eq!(out, [1, 16, 200, 20]);
        assert_eq!(back[..5], [2, 11, 12, 14, 20]);
    }

    /// Keeps what the server lets a client take up again.
    #[derive(Default)]
    struct Held(std::sync::Mutex<Option<Session>>);
    impl Watch for Held {
        fn session(&self, session: Session) {
            *self.0.lock().unwrap() = Some(session);
        }
    }
    #[test]
    fn sessions_go_on() {
        let request = b"GET /secure HTTP/1.1\r\n\r\n";
        let keep = Keep::default();
        // Each connection takes up the session of the one before it.
        let run = |site: Site, held: &Arc<Held>, last: Option<&Session>, early| {
            let watch: Arc<dyn Watch> = held.clone();
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            std::thread::scope(|scope| {
                scope.spawn(move || {
                    let server = accept(listener.accept().unwrap().0, &site).unwrap();
                    answer(server).unwrap();
                });
                let settings = Settings {
                    trust: Trust::Anyone,
                    session: last,
                    watch: Some(&watch),
                    early,
                    ..Settings::default()
                };
                let mut client = Client::connect(socket, b"127.0.0.1", &settings).unwrap();
                // No session counts before the caller accepts the server.
                assert!(last.is_some() || held.0.lock().unwrap().is_none());
                client.keep();
                let ahead = early.filter(|_| last.is_some_and(|l| l.early > 0 && l.fresh()));
                assert_eq!(client.ahead(), ahead.map_or(0, <[u8]>::len));
                client.write_all(&request[client.early()..]).unwrap();
                let mut response = Vec::new();
                client.read_to_end(&mut response).unwrap();
                assert!(response.ends_with(b"tls\n"));
                assert_eq!(client.certificates(), [identity()]);
                (client.resumed(), client.early())
            })
        };
        let modern = Site {
            keep: Some(&keep),
            early: 1000,
            ..Site::default()
        };
        let older = Site {
            newest: Version::Tls12,
            ..modern
        };
        let short = Site {
            extended: false,
            ..older
        };
        let again = Site {
            cookie: Some(9),
            ..modern
        };
        let refuses = Site {
            takes: false,
            ..modern
        };
        let early = Some(&request[..]);
        let all = request.len();
        for (site, early, taken) in [
            (modern, None, 0),
            (modern, early, all),
            (refuses, early, 0),
            (again, early, 0),
            (again, None, 0),
            (older, None, 0),
            (short, early, 0),
        ] {
            let held = Arc::new(Held::default());
            assert_eq!(run(site, &held, None, None), (false, 0));
            let first = held.0.lock().unwrap().take().unwrap();
            assert_eq!(
                first.early(),
                if site.newest == Version::Tls13 {
                    1000
                } else {
                    0
                }
            );
            assert_eq!(run(site, &held, Some(&first), early), (true, taken));
            // A server that knows nothing of it does the whole handshake.
            let fresh = Keep::default();
            let forgets = Site {
                keep: Some(&fresh),
                ..site
            };
            assert_eq!(run(forgets, &held, Some(&first), early), (false, 0));
            // Nothing goes ahead with a session that got too old.
            let old = Session {
                life: std::time::Duration::ZERO,
                ..first
            };
            assert_eq!(run(site, &held, Some(&old), early), (false, 0));
        }
    }
}
