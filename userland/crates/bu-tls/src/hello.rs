//! The hello messages, and the key exchange that they start (RFC 8446
//! sections 4.1 and 4.2). One ClientHello offers both versions.
use super::client::allows;
use super::*;
use crate::x25519::{x25519, x25519_basepoint};

pub(super) const X25519: u16 = 29;
pub(super) const P256: u16 = 23;
pub(super) const P384: u16 = 24;
/// The signatures that verify can check, for the certificate chain too.
pub(super) const SCHEMES: [u8; 16] = [4, 3, 5, 3, 8, 4, 8, 5, 8, 6, 4, 1, 5, 1, 6, 1];

/// The client's half of each key exchange.
pub(super) struct Secrets {
    x25519: [u8; 32],
    p256: ec::P256Secret,
    p384: ec::P384Secret,
}
impl Secrets {
    pub(super) fn new() -> io::Result<Self> {
        Ok(Self {
            x25519: random()?,
            p256: ec::P256Secret::p256(random()?),
            p384: ec::P384Secret::p384(random()?),
        })
    }
    #[cfg(test)]
    pub(super) fn with_p256(seed: [u8; 48]) -> Self {
        Self {
            x25519: [7; 32],
            p256: ec::P256Secret::p256(seed),
            p384: ec::P384Secret::p384([7; 64]),
        }
    }
    pub(super) fn public(&self, group: u16) -> Vec<u8> {
        match group {
            X25519 => x25519_basepoint(&self.x25519).to_vec(),
            P256 => self.p256.public(),
            _ => self.p384.public(),
        }
    }
    pub(super) fn shared(&self, group: u16, key: &[u8]) -> io::Result<Vec<u8>> {
        let bad = || invalid("invalid key share");
        match group {
            X25519 => {
                let shared = x25519(&self.x25519, key.try_into().map_err(|_| bad())?);
                // RFC 8446 §7.4.2 and RFC 8422 §5.11 require this check. A
                // validated point of the others yields a fixed-width x.
                ensure(!ct_eq(&shared, &[0; 32]))?;
                Ok(shared.to_vec())
            }
            P256 => Ok(self.p256.shared(self.p256.peer(key).ok_or_else(bad)?)),
            P384 => Ok(self.p384.shared(self.p384.peer(key).ok_or_else(bad)?)),
            _ => Err(invalid("unsupported key share")),
        }
    }
}

/// What this client offers.
pub(super) struct Offer<'a> {
    pub(super) host: &'a [u8],
    pub(super) protocols: &'a [&'a [u8]],
    pub(super) modern: bool,
    pub(super) older: bool,
    /// Which lists to keep to.
    pub(super) settings: &'a Settings<'a>,
    /// Section 4.1.2: an echo of this makes TLS 1.3 look like a resumption
    /// to devices that know only TLS 1.2 (appendix D.4).
    /// The number of a session of TLS 1.2 has to be here instead.
    pub(super) session: Vec<u8>,
    /// The ticket to use, and whether data follows at once.
    pub(super) ticket: Option<(&'a Session, bool)>,
}
impl Offer<'_> {
    pub(super) fn message(&self, secrets: &Secrets, random: &[u8; 32]) -> io::Result<Vec<u8>> {
        let host = self.host;
        ensure((1..=253).contains(&host.len()) && host.is_ascii() && !host.contains(&0))?;
        let mut hello = vec![3, 3];
        hello.extend(random);
        hello.extend(sized(1, &self.session));
        let modern = MODERN.iter().filter(|_| self.modern);
        let older = OLDER.iter().filter(|_| self.older).map(|(suite, _)| suite);
        let suites: Vec<u8> = modern
            .chain(older)
            .filter(|suite| allows(self.settings.suites, suite.id))
            .flat_map(|suite| suite.id.to_be_bytes())
            .collect();
        if suites.is_empty() {
            return Err(invalid("no suite is left to offer"));
        }
        hello.extend(sized(2, &suites));
        hello.extend([1, 0]);
        let mut ext = Vec::new();
        if address(host).is_none() {
            // RFC 6066 section 3: a name without its final dot, never an address.
            let mut name = vec![0];
            name.extend(sized(2, host.strip_suffix(b".").unwrap_or(host)));
            ext.extend(extension(0, &sized(2, &name)));
        }
        if self.settings.status {
            // RFC 6066 section 8: OCSP, with no names and no extensions.
            ext.extend(extension(5, &[1, 0, 0, 0, 0]));
        }
        let group = |code: &u16| allows(self.settings.groups, *code);
        let groups: Vec<u8> = [X25519, P256, P384]
            .into_iter()
            .filter(group)
            .flat_map(u16::to_be_bytes)
            .collect();
        ext.extend(extension(10, &sized(2, &groups)));
        let schemes: Vec<u8> = SCHEMES
            .chunks_exact(2)
            .filter(|s| allows(self.settings.schemes, u16::from_be_bytes([s[0], s[1]])))
            .flatten()
            .copied()
            .collect();
        ext.extend(extension(13, &sized(2, &schemes)));
        if !self.protocols.is_empty() {
            let list: Vec<u8> = self.protocols.iter().flat_map(|p| sized(1, p)).collect();
            ext.extend(extension(16, &sized(2, &list)));
        }
        if self.older {
            // Uncompressed points (RFC 8422), the extended master secret (RFC
            // 7627), and no renegotiation so far (RFC 5746).
            ext.extend(extension(11, &[1, 0]));
            ext.extend(extension(23, &[]));
            ext.extend(extension(0xff01, &[0]));
        }
        if self.modern {
            let versions: &[u8] = if self.older { &[3, 4, 3, 3] } else { &[3, 4] };
            ext.extend(extension(43, &sized(1, versions)));
            // P-384 alone leaves this empty, and then the server asks.
            let shares: Vec<u8> = [X25519, P256]
                .into_iter()
                .filter(group)
                .flat_map(|group| extension(group, &secrets.public(group)))
                .collect();
            // A ticket counts only together with a key exchange (section 4.2.9).
            ext.extend(extension(45, &[1, 1]));
            ext.extend(extension(51, &sized(2, &shares)));
        }
        let ticket = self.ticket;
        if ticket.is_some_and(|(_, early)| early) {
            ext.extend(extension(42, &[]));
        }
        if let Some((session, _)) = ticket {
            ext.extend(session::offer(session));
        }
        hello.extend(sized(2, &ext));
        let mut hello = message(1, &hello);
        if let Some((session, _)) = ticket {
            session::bind(&mut hello, &[], session.suite.bits, &session.secret);
        }
        Ok(hello)
    }
}

// RFC 8446 section 4.1.3: the random value that marks a HelloRetryRequest.
pub(super) const RETRY: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91,
    0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

/// A ServerHello or HelloRetryRequest, before its extensions are judged.
pub(super) struct Reply<'a> {
    pub(super) random: &'a [u8],
    pub(super) session: &'a [u8],
    pub(super) suite: u16,
    pub(super) extensions: Vec<(u16, &'a [u8])>,
}
impl<'a> Reply<'a> {
    pub(super) fn parse(mut body: &'a [u8]) -> io::Result<Self> {
        match number(&mut body, 2)? {
            0x303 => {}
            0x300..=0x302 => {
                return Err(invalid("the server has no TLS version newer than 1.1"));
            }
            _ => return Err(invalid("invalid TLS version")),
        }
        let random = take(&mut body, 32)?;
        let session = vector(&mut body, 1)?;
        let suite = number(&mut body, 2)? as u16;
        ensure(session.len() <= 32 && number(&mut body, 1)? == 0)?;
        let mut extensions = Vec::new();
        // TLS 1.2 can leave out an empty list (RFC 5246 section 7.4.1.3).
        if !body.is_empty() {
            let mut list = vector(&mut body, 2)?;
            ensure(body.is_empty())?;
            while !list.is_empty() {
                let kind = number(&mut list, 2)? as u16;
                let value = vector(&mut list, 2)?;
                ensure(extensions.len() < 32 && extensions.iter().all(|(k, _)| *k != kind))?;
                extensions.push((kind, value));
            }
        }
        Ok(Self {
            random,
            session,
            suite,
            extensions,
        })
    }
    pub(super) fn retries(&self) -> bool {
        self.random == RETRY
    }
    /// Whether the server chose TLS 1.3, in supported_versions.
    pub(super) fn modern(&self) -> bool {
        self.retries() || self.extensions.iter().any(|(kind, _)| *kind == 43)
    }
    /// The suite of a TLS 1.3 reply to a hello with this session.
    fn modern_suite(&self, session: &[u8]) -> io::Result<Suite> {
        ensure(self.session == session)?;
        ensure(self.extensions.contains(&(43, &[3, 4])))?;
        let suite = MODERN.into_iter().find(|suite| suite.id == self.suite);
        suite.ok_or_else(|| invalid("unsupported TLS suite"))
    }
    /// The suite of a TLS 1.2 reply, and whether it needs a key on a curve.
    pub(super) fn older_suite(&self) -> io::Result<(Suite, bool)> {
        let suite = OLDER.into_iter().find(|(suite, _)| suite.id == self.suite);
        suite.ok_or_else(|| invalid("unsupported TLS suite"))
    }
}

/// What a HelloRetryRequest changes: the suite is now fixed, and the next
/// ClientHello has a cookie, a share for another group, or both (sections
/// 4.1.4 and 4.2.8).
#[derive(Debug, PartialEq)]
pub(super) struct Retry<'a> {
    pub(super) suite: Suite,
    pub(super) cookie: Option<&'a [u8]>,
    pub(super) group: Option<u16>,
}
pub(super) fn retry_request<'a>(reply: &Reply<'a>, session: &[u8]) -> io::Result<Retry<'a>> {
    let suite = reply.modern_suite(session)?;
    let mut retry = Retry {
        suite,
        cookie: None,
        group: None,
    };
    for &(kind, value) in &reply.extensions {
        let mut rest = value;
        match kind {
            43 => continue,
            44 => {
                ensure(!vector(&mut rest, 2)?.is_empty())?;
                retry.cookie = Some(value);
            }
            51 => {
                // The other groups have a share already.
                let group = number(&mut rest, 2)? as u16;
                ensure(group == P384)?;
                retry.group = Some(group);
            }
            _ => return Err(invalid("unexpected HelloRetryRequest extension")),
        }
        ensure(rest.is_empty())?;
    }
    if retry.cookie.is_none() && retry.group.is_none() {
        return Err(invalid("HelloRetryRequest changes nothing"));
    }
    Ok(retry)
}

/// The first ClientHello again, with what the server asked for (section 4.1.2).
/// A ticket stays only if it goes with the suite. `asked` is the request.
pub(super) fn hello_again(
    first: &[u8],
    asked: &[u8],
    retry: &Retry,
    secrets: &Secrets,
    ticket: Option<&Session>,
) -> io::Result<Vec<u8>> {
    let body = &first[4..];
    let mut rest = body;
    take(&mut rest, 34)?;
    vector(&mut rest, 1)?;
    vector(&mut rest, 2)?;
    vector(&mut rest, 1)?;
    let mut hello = body[..body.len() - rest.len()].to_vec();
    let mut old = vector(&mut rest, 2)?;
    let mut ext = Vec::new();
    while !old.is_empty() {
        let kind = number(&mut old, 2)? as u16;
        let value = vector(&mut old, 2)?;
        match retry.group.filter(|_| kind == 51) {
            // The server skips early data then (section 4.2.10).
            None if matches!(kind, 41 | 42) => {}
            Some(group) => {
                let share = extension(group, &secrets.public(group));
                ext.extend(extension(kind, &sized(2, &share)));
            }
            None => ext.extend(extension(kind, value)),
        }
    }
    if let Some(cookie) = retry.cookie {
        ext.extend(extension(44, cookie));
    }
    if let Some(session) = ticket {
        ext.extend(session::offer(session));
    }
    ensure(rest.is_empty() && ext.len() <= 0xffff)?;
    hello.extend(sized(2, &ext));
    let mut hello = message(1, &hello);
    if let Some(session) = ticket {
        let bits = session.suite.bits;
        let before = retried(bits, first, asked, &[]);
        session::bind(&mut hello, &before, bits, &session.secret);
    }
    Ok(hello)
}

/// Section 4.4.1: after a retry, a hash stands for the first ClientHello.
pub(super) fn retried(bits: usize, first: &[u8], retry: &[u8], second: &[u8]) -> Vec<u8> {
    let mut log = message(254, &hash(bits, first));
    log.extend(retry);
    log.extend(second);
    log
}

/// The suite, the group, the server's half of the key exchange, and whether it
/// took the one `ticket`.
pub(super) fn server_hello<'a>(
    reply: &Reply<'a>,
    session: &[u8],
    ticket: Option<&Session>,
) -> io::Result<(Suite, u16, &'a [u8], bool)> {
    // A server gets one retry per connection (RFC 8446 section 4.1.4).
    ensure(!reply.retries())?;
    let suite = reply.modern_suite(session)?;
    let mut share = None;
    let mut resumed = false;
    for &(kind, mut value) in &reply.extensions {
        match kind {
            43 => {}
            41 if ticket.is_some_and(|ticket| ticket.suite.bits == suite.bits) => {
                ensure(value == [0, 0])?;
                resumed = true;
            }
            51 => {
                let group = number(&mut value, 2)? as u16;
                share = Some((group, vector(&mut value, 2)?));
                ensure(value.is_empty())?;
            }
            _ => return Err(invalid("unexpected ServerHello extension")),
        }
    }
    let (group, key) = share.ok_or_else(|| invalid("missing key share"))?;
    Ok((suite, group, key, resumed))
}

/// The protocol of RFC 7301 that the server chose from the offer.
pub(super) fn chosen(mut value: &[u8], offered: &[&[u8]]) -> io::Result<Vec<u8>> {
    let mut list = vector(&mut value, 2)?;
    let name = vector(&mut list, 1)?;
    ensure(value.is_empty() && list.is_empty() && offered.contains(&name))?;
    Ok(name.to_vec())
}
