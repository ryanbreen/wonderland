//! TLS for versions 1.3 (RFC 8446) and 1.2 (RFC 5246), a client's side and a
//! server's. A client that asks for them gets versions 1.1 (RFC 4346) and 1.0 (RFC 2246) too,
//! whose handshake rests on MD5 and SHA-1. No session is renegotiated.
#![forbid(unsafe_code)]
#[cfg(test)]
mod damaged;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::io::{self, Read, Write};
use std::sync::Arc;

use bu_cipher::{aes, camellia, ccm, chacha, ct_eq, dh, ec, edwards, gcm, hash, hmac, locked};
use bu_cipher::{mlkem, pads, random, x25519, x448, PAIR};

mod cbc;
mod cert;
mod client;
pub mod dtls;
mod exchange;
mod export;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
mod hello;
mod identity;
mod keylog;
mod lattice;
mod met;
pub mod names;
mod older;
pub mod pin;
pub mod pkcs12;
mod premaster;
pub mod quic;
mod record;
pub mod server;
mod session;
pub mod srp;
mod wait;
/// For programs that show, make, and examine certificates, and not only trust them.
pub mod x509 {
    pub use crate::cert::describe::{extension, integer, line, parts, text, time};
    pub use crate::cert::examine::*;
    pub use crate::cert::form;
    pub use crate::cert::objects::*;
    pub use crate::cert::view::*;
    /// The authorities that the system trusts.
    pub fn anchors() -> std::io::Result<Vec<Vec<u8>>> {
        #[cfg(not(target_os = "macos"))]
        return crate::cert::anchors();
        // The keychain answers for connections, and a file has the same authorities.
        #[cfg(target_os = "macos")]
        {
            let mut own = Vec::new();
            crate::cert::import(&std::fs::read("/etc/ssl/cert.pem")?, true, &mut own);
            Ok(own)
        }
    }
}
pub use bu_cipher::locked::Shut;
pub use cert::{endpoint, printable, Answer, Card, Inquiry, Naming, Revocations, Sheet, Status};
pub use client::{Asked, Authorities, Client, Grounds, Settings, Trust, Version};
pub use export::Exporter;
pub use identity::{Identity, IdentityError};
pub use keylog::KeyLog;
pub use met::Met;
use record::*;
pub use session::{Piece, Saved, Session, Watch};

/// A failure that the caller may want to tell from other bad data. It is
/// inside the `io::Error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The server gave up, with this alert (RFC 8446 section 6).
    Alert(u8),
    /// The server did not prove that it is the one asked for.
    Untrusted(Reason),
    /// The answer is not one of TLS.
    Foreign,
    /// A message came where it has no place.
    Unexpected,
    /// The connection ended before TLS did, so that someone may have cut it.
    Cut,
    /// The settings leave no group, or no signature, to offer.
    NoGroup,
    NoScheme,
    /// The same for the suites.
    NoSuite,
    /// The group that the server chose for a login is not a known one.
    Group,
    /// The key of the server's certificate is on a curve that was not offered.
    Curve,
    /// The field that the server chose for a Diffie-Hellman exchange is too small.
    Field,
    /// The server lacks what `Settings::extended` or `Settings::outside` asks for.
    Extended,
    Outside,
    /// It has no version of TLS that is new enough.
    Version,
}
impl From<Fault> for io::Error {
    fn from(fault: Fault) -> Self {
        let kind = match fault {
            Fault::Cut => io::ErrorKind::UnexpectedEof,
            _ => io::ErrorKind::InvalidData,
        };
        Self::new(kind, fault)
    }
}
/// Why a server's certificate does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// It is for another name.
    Name,
    /// Its form or its key is unknown here.
    Form,
    /// No good path leads from it to an authority. The number is that of
    /// verify(1ssl).
    Path(u8),
}
impl Reason {
    pub fn text(self) -> &'static str {
        match self {
            Self::Name => "the certificate is for another name",
            Self::Form => "the server's certificate has an unsupported form or key",
            Self::Path(code) => cert::text(code),
        }
    }
}
/// All that is wrong with the certificate of a server, for `Trust::Noted`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Doubts {
    /// No good path leads from it to an authority, as in `Reason::Path`. Its own
    /// dates do not matter here, and those of an authority count as its lack.
    pub path: Option<u8>,
    /// Its time is over, which is 10, or has not begun, which is 9.
    pub date: Option<u8>,
    /// It is for another name.
    pub name: bool,
}
impl Doubts {
    pub fn any(self) -> bool {
        self != Self::default()
    }
}
impl Fault {
    /// The fault behind an error, if one of these caused it.
    pub fn of(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref().copied()
    }
    /// The alert that tells the server about an error, if it needs one (RFC
    /// 8446 section 6.2).
    fn answer(error: &io::Error) -> Option<u8> {
        match Self::of(error) {
            Some(Self::Alert(_) | Self::Foreign | Self::Untrusted(Reason::Name)) => None,
            Some(Self::Curve) => Some(47),
            Some(Self::Field | Self::Extended | Self::Outside) => Some(40),
            Some(Self::Unexpected) => Some(10),
            Some(Self::Cut) => Some(50),
            Some(Self::NoGroup | Self::NoScheme | Self::NoSuite) => Some(80),
            Some(Self::Group) => Some(71),
            Some(Self::Version) => Some(70),
            Some(Self::Untrusted(Reason::Form)) => Some(43),
            Some(Self::Untrusted(Reason::Path(code))) => Some(cert::refusal(code)),
            None => match error.kind() {
                io::ErrorKind::UnexpectedEof => Some(50),
                io::ErrorKind::InvalidData => Some(47),
                _ => None,
            },
        }
    }
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = match self {
            Self::Untrusted(reason) => return f.write_str(reason.text()),
            Self::Foreign => return f.write_str("wrong version number"),
            Self::Cut => return f.write_str("the connection ended before TLS did"),
            Self::Unexpected => return f.write_str("unexpected TLS message"),
            Self::NoGroup => return f.write_str("no suitable groups"),
            Self::NoSuite => return f.write_str("no ciphers available"),
            Self::Group => return f.write_str("the server's group is not one of RFC 5054"),
            Self::Curve => return f.write_str("wrong curve"),
            Self::Field => return f.write_str("dh key too small"),
            Self::Extended => return f.write_str("no extended master secret"),
            Self::Outside => return f.write_str("no encrypt-then-MAC"),
            Self::Version => return f.write_str("the server has only an older TLS version"),
            Self::NoScheme => return f.write_str("no suitable signature algorithm"),
            Self::Alert(code) => *code,
        };
        let name = match code {
            0 => "closed",
            40 => "handshake failure",
            42 => "bad certificate",
            43 => "unsupported certificate",
            44 => "certificate revoked",
            45 => "certificate expired",
            46 => "certificate unknown",
            47 => "illegal parameter",
            48 => "unknown authority",
            49 => "access denied",
            70 => "protocol version",
            71 => "insufficient security",
            80 => "internal error",
            112 => "unrecognized name",
            116 => "certificate required",
            120 => "no application protocol",
            _ => return write!(f, "the server ended TLS with alert {code}"),
        };
        write!(f, "the server ended TLS: {name}")
    }
}
impl std::error::Error for Fault {}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
fn alert(data: &[u8]) -> io::Error {
    match data {
        [1 | 2, code] => Fault::Alert(*code).into(),
        _ => invalid("invalid TLS alert"),
    }
}
fn ensure(ok: bool) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(invalid("invalid TLS message"))
    }
}
/// What a certificate in DER says about this name.
pub fn named(certificate: &[u8], host: &[u8]) -> Naming {
    cert::naming(&[certificate.to_vec()], host)
}
/// The address that a host name stands for, without its zone (RFC 6874).
pub fn address(host: &[u8]) -> Option<std::net::IpAddr> {
    let text = std::str::from_utf8(host).ok()?;
    text.split('%').next()?.parse().ok()
}

fn take<'a>(s: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
    let (part, rest) = s
        .split_at_checked(n)
        .ok_or_else(|| invalid("truncated TLS message"))?;
    *s = rest;
    Ok(part)
}
fn number(s: &mut &[u8], n: usize) -> io::Result<usize> {
    Ok(take(s, n)?.iter().fold(0, |a, b| 256 * a + usize::from(*b)))
}
fn vector<'a>(s: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
    let len = number(s, n)?;
    take(s, len)
}
/// A vector of two-byte codes, which has at least one.
fn codes<'a>(s: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let list = vector(s, 2)?;
    ensure(!list.is_empty() && list.len() % 2 == 0)?;
    Ok(list)
}
fn sized(n: usize, b: &[u8]) -> Vec<u8> {
    let mut out = b.len().to_be_bytes()[std::mem::size_of::<usize>() - n..].to_vec();
    out.extend(b);
    out
}
fn message(t: u8, b: &[u8]) -> Vec<u8> {
    let mut out = vec![t];
    out.extend(sized(3, b));
    out
}
fn extension(t: u16, b: &[u8]) -> Vec<u8> {
    let mut out = t.to_be_bytes().to_vec();
    out.extend(sized(2, b));
    out
}
#[cfg(any(test, feature = "fixture"))]
fn plain(w: &mut impl Write, minor: u8, body: &[u8]) -> io::Result<()> {
    Handshake::default().say(w, minor, body)
}

// The entire transcript, including DER, is capped at 1 MiB. A record can
// contain several messages, but a change of keys must end at its boundary.
const LIMIT: usize = 1024 * 1024;
fn complete(bytes: &[u8]) -> io::Result<Option<usize>> {
    if bytes.len() < 4 {
        return Ok(None);
    }
    let end = 4 + number(&mut &bytes[1..], 3)?;
    ensure(end <= LIMIT)?;
    Ok((bytes.len() >= end).then_some(end))
}
/// A change_cipher_spec record (RFC 5246 section 7.1). TLS 1.3 sends one
/// before the second flight, for those in between (RFC 8446 appendix D.4).
const CHANGE: [u8; 6] = [20, 3, 3, 0, 1, 1];
#[derive(Default)]
struct Handshake {
    log: Vec<u8>,
    pending: Vec<u8>,
    /// The version that the server chose, or until then the newest on offer.
    version: Version,
    /// How many warnings came. Something has to come of them at last.
    warnings: u8,
    /// How many bytes of the caller went out before the server said anything.
    ahead: usize,
    watch: Option<Arc<dyn Watch>>,
    /// What DTLS has to know of it, and it of DTLS.
    link: Option<dtls::Link>,
}
impl Handshake {
    fn tell(&self, out: bool, piece: Piece, data: &[u8]) {
        if let Some(watch) = &self.watch {
            watch.piece(out, self.version, piece, data);
        }
    }
    /// The keys of TLS up to 1.2 for each direction, whose records the same one hears of. Over
    /// datagrams they are somebody else's.
    fn keys(&self, (tx, rx): (Traffic, Traffic)) -> (Traffic, Traffic) {
        let (tx, rx) = match &self.link {
            Some(link) => link.exchange(tx, rx),
            None => (tx, rx),
        };
        (tx.heard(&self.watch), rx.heard(&self.watch))
    }
    /// The messages so far, as hashes and signatures of TLS up to 1.2 have them.
    fn past(&self) -> Cow<'_, [u8]> {
        dtls::past(self.link.as_ref(), &self.log)
    }
    /// Send a message in the clear, in records of its own. A first ClientHello
    /// has 1 as the last part of its version (RFC 8446 section 5.1).
    fn say(&self, w: &mut impl Write, version: u8, message: &[u8]) -> io::Result<()> {
        let mut out = Vec::new();
        // A retry cookie can push a ClientHello past one record.
        for part in message.chunks(16384) {
            let mut header = vec![22, 3, version];
            header.extend((part.len() as u16).to_be_bytes());
            self.tell(true, Piece::Header, &header);
            out.extend(header);
            out.extend(part);
        }
        self.tell(true, Piece::Message, message);
        w.write_all(&out)?;
        w.flush()
    }
    fn change(&self, w: &mut impl Write) -> io::Result<()> {
        let mut out = CHANGE;
        out[2] = self.version.minor();
        self.tell(true, Piece::Header, &out[..5]);
        self.tell(true, Piece::Change, &out[5..]);
        w.write_all(&out)
    }
    /// Give up, and tell the server why with an alert in the clear.
    fn refuse(&self, w: &mut impl Write, code: u8) -> io::Result<()> {
        let out = [21, 3, self.version.minor(), 0, 2, 2, code];
        self.tell(true, Piece::Header, &out[..5]);
        self.tell(true, Piece::Alert, &out[5..]);
        w.write_all(&out)?;
        w.flush()
    }
    async fn next(
        &mut self,
        r: &mut impl Read,
        keys: Option<&mut Traffic>,
        expected: u8,
    ) -> io::Result<Vec<u8>> {
        self.next_one_of(r, keys, &[expected]).await
    }
    async fn next_one_of(
        &mut self,
        r: &mut impl Read,
        mut keys: Option<&mut Traffic>,
        expected: &[u8],
    ) -> io::Result<Vec<u8>> {
        loop {
            if let Some(n) = complete(&self.pending)? {
                if !expected.contains(&self.pending[0]) {
                    return Err(Fault::Unexpected.into());
                }
                ensure(self.log.len() + n <= LIMIT)?;
                self.tell(false, Piece::Message, &self.pending[..n]);
                return Ok(self.pending.drain(..n).collect());
            }
            let (kind, data) = if let Some(k) = &mut keys {
                k.recv(r, true).await?
            } else {
                let (h, data) = frame(r, |own| self.tell(false, Piece::Header, own)).await?;
                // Section 5: drop change_cipher_spec, which a server may
                // send right after its first handshake message. Before TLS 1.3 it
                // has a meaning and a place.
                if h[0] == 20 && data == [1] && self.version == Version::Tls13 {
                    self.tell(false, Piece::Change, &data);
                    continue;
                }
                if h[0] == 21 {
                    self.tell(false, Piece::Alert, &data);
                }
                ensure(data.len() <= 16384)?;
                (h[0], data)
            };
            if kind == 21 {
                // Until TLS 1.3 is chosen, a warning, such as one about a name
                // that the server does not know, ends nothing.
                let modern = keys.as_ref().is_some_and(|keys| keys.secret.is_some());
                if !modern && matches!(data[..], [1, code] if code > 0) && self.warnings < 5 {
                    self.warnings += 1;
                    continue;
                }
                return Err(alert(&data));
            }
            if kind != 22 {
                return Err(Fault::Unexpected.into());
            }
            ensure(!data.is_empty())?;
            self.pending.extend(data)
        }
    }
}

/// What a message with certificates has.
#[derive(Default)]
struct Shown {
    chain: Vec<Vec<u8>>,
    /// The status of the first one (RFC 6066 section 8), if the client asked.
    status: Option<Vec<u8>>,
}
/// CertificateStatus (RFC 6066 section 8).
fn stapled(mut body: &[u8]) -> io::Result<Vec<u8>> {
    ensure(number(&mut body, 1)? == 1)?;
    let status = vector(&mut body, 3)?;
    ensure(body.is_empty())?;
    Ok(status.to_vec())
}
impl Shown {
    /// The certificates of a TLS 1.3 message (section 4.4.2). `asked` tells
    /// whether the client wants the status.
    fn modern(mut body: &[u8], asked: bool) -> io::Result<Self> {
        ensure(vector(&mut body, 1)?.is_empty())?;
        Self::read(body, true, asked)
    }
    /// A list of certificates, of which each has extensions in TLS 1.3.
    fn read(mut body: &[u8], modern: bool, asked: bool) -> io::Result<Self> {
        let mut list = vector(&mut body, 3)?;
        ensure(body.is_empty())?;
        let mut shown = Self::default();
        while !list.is_empty() {
            ensure(shown.chain.len() < 12)?;
            let der = vector(&mut list, 3)?;
            ensure(!der.is_empty())?;
            let mut extensions = if modern { vector(&mut list, 2)? } else { &[] };
            while !extensions.is_empty() {
                let kind = number(&mut extensions, 2)?;
                let value = vector(&mut extensions, 2)?;
                ensure(kind == 5 && asked)?;
                // That of an issuer counts for nothing here.
                if shown.chain.is_empty() {
                    ensure(shown.status.is_none())?;
                    shown.status = Some(stapled(value)?);
                }
            }
            shown.chain.push(der.to_vec());
        }
        Ok(shown)
    }
}
/// The bytes that CertificateVerify signs (section 4.4.3).
fn signed(who: &str, bits: usize, log: &[u8]) -> Vec<u8> {
    let mut signed = vec![32; 64];
    signed.extend(format!("TLS 1.3, {who} CertificateVerify\0").bytes());
    signed.extend(hash(bits, log));
    signed
}
struct Schedule {
    client: Traffic,
    server: Traffic,
    master: Vec<u8>,
}

impl Schedule {
    /// `ticket` is the key of a session that both sides take up again.
    fn new(suite: Suite, ticket: Option<&[u8]>, shared: &[u8], log: &[u8]) -> Self {
        let bits = suite.bits;
        let zero = vec![0; bits / 8];
        let next =
            |secret: &[u8], input: &[u8]| hmac(bits, &derive(bits, secret, b"derived", &[]), input);
        let hs = next(&session::early(bits, ticket.unwrap_or(&zero)), shared);
        Self {
            client: Traffic::new(suite, derive(bits, &hs, b"c hs traffic", log)),
            server: Traffic::new(suite, derive(bits, &hs, b"s hs traffic", log)),
            master: next(&hs, &zero),
        }
    }
    fn application(&self, log: &[u8]) -> (Traffic, Traffic) {
        let suite = self.client.suite;
        let traffic = |name| {
            let keys = Traffic::new(suite, derive(suite.bits, &self.master, name, log));
            keys.heard(&self.client.watch)
        };
        (traffic(b"c ap traffic"), traffic(b"s ap traffic"))
    }
    /// What the keys of tickets come from, after the client's Finished.
    fn resumption(&self, log: &[u8]) -> Vec<u8> {
        derive(self.client.suite.bits, &self.master, b"res master", log)
    }
}
