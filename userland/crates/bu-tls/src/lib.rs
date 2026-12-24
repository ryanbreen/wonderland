//! TLS client for versions 1.3 (RFC 8446) and 1.2 (RFC 5246). TLS 1.2 is
//! limited to ECDHE key exchange and AEAD ciphers. Nothing older is offered,
//! and no session is renegotiated.
#![forbid(unsafe_code)]
#[cfg(test)]
mod tests;

use std::io::{self, Read, Write};
// Safe, portable portions of Breenix's FIPS 197, SP 800-38D, RFC 8439,
// and RFC 7748 implementations, kept self-contained for the portable core.
mod aes;
mod cert;
mod chacha;
mod client;
mod des;
mod ec;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
mod hello;
mod identity;
mod locked;
pub mod names;
mod num;
mod older;
pub mod pin;
mod pkcs12;
mod poly1305;
mod record;
mod rsa;
mod session;
mod x25519;
pub use cert::{Naming, Revocations, Status};
pub use client::{Authorities, Client, Settings, Trust, Version};
pub use identity::{Identity, IdentityError};
pub use locked::Shut;
use record::*;
pub use session::{Session, Watch};

/// A failure that the caller may want to tell from other bad data. It is
/// inside the `io::Error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The server gave up, with this alert (RFC 8446 section 6).
    Alert(u8),
    /// The server did not prove that it is the one asked for.
    Untrusted(Reason),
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
impl Fault {
    /// The fault behind an error, if one of these caused it.
    pub fn of(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref().copied()
    }
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = match self {
            Self::Untrusted(reason) => return f.write_str(reason.text()),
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
        [1 | 2, code] => io::Error::new(io::ErrorKind::InvalidData, Fault::Alert(*code)),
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
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    // Lengths are public. Keep the accumulator opaque through every iteration.
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .fold(0u8, |v, (x, y)| std::hint::black_box(v | (x ^ y)))
            == 0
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
fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut key = [0; N];
    if bu_sys::random_bytes(&mut key)? != N {
        return Err(io::Error::other("short random read"));
    }
    Ok(key)
}
fn plain(w: &mut impl Write, body: &[u8]) -> io::Result<()> {
    let mut out = Vec::new();
    // A retry cookie can push a ClientHello past one record (section 5.1).
    for part in body.chunks(16384) {
        out.extend([22, 3, 3]);
        out.extend(sized(2, part));
    }
    w.write_all(&out)?;
    w.flush()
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
#[derive(Default)]
struct Handshake {
    log: Vec<u8>,
    pending: Vec<u8>,
    /// TLS 1.2 is chosen, where change_cipher_spec has a meaning and a place.
    older: bool,
}
impl Handshake {
    fn next(
        &mut self,
        r: &mut impl Read,
        keys: Option<&mut Traffic>,
        expected: u8,
    ) -> io::Result<Vec<u8>> {
        self.next_one_of(r, keys, &[expected])
    }
    fn next_one_of(
        &mut self,
        r: &mut impl Read,
        mut keys: Option<&mut Traffic>,
        expected: &[u8],
    ) -> io::Result<Vec<u8>> {
        loop {
            if let Some(n) = complete(&self.pending)? {
                ensure(expected.contains(&self.pending[0]) && self.log.len() + n <= LIMIT)?;
                return Ok(self.pending.drain(..n).collect());
            }
            let (kind, data) = if let Some(k) = &mut keys {
                k.recv(r, true)?
            } else {
                let (h, data) = frame(r)?;
                // Section 5: drop change_cipher_spec, which a server may
                // send right after its first handshake message.
                if h[0] == 20 && data == [1] && !self.older {
                    continue;
                }
                ensure(data.len() <= 16384)?;
                (h[0], data)
            };
            if kind == 21 {
                return Err(alert(&data));
            }
            ensure(kind == 22 && !data.is_empty())?;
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
        let traffic = |name| Traffic::new(suite, derive(suite.bits, &self.master, name, log));
        (traffic(b"c ap traffic"), traffic(b"s ap traffic"))
    }
    /// What the keys of tickets come from, after the client's Finished.
    fn resumption(&self, log: &[u8]) -> Vec<u8> {
        derive(self.client.suite.bits, &self.master, b"res master", log)
    }
}
