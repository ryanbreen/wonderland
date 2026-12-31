//! The hello messages, and the key exchange that they start (RFC 8446
//! sections 4.1 and 4.2). One ClientHello offers both versions.
use super::exchange::Secrets;
use super::*;

/// The signatures that verify can check, for the certificate chain too, the
/// preferred ones first.
pub(super) const SCHEMES: [u16; 22] = [
    lattice::SCHEMES[0],
    lattice::SCHEMES[1],
    lattice::SCHEMES[2],
    0x403,
    0x503,
    0x603,
    0x807,
    0x808,
    0x81a,
    0x81b,
    0x81c,
    0x809,
    0x80a,
    0x80b,
    0x804,
    0x805,
    0x806,
    0x401,
    0x501,
    0x601,
    0x303,
    0x301,
];
/// The schemes that the settings leave, without those that no version on offer
/// has.
pub(super) fn schemes(settings: &Settings) -> Vec<u16> {
    let own = match settings.schemes {
        [] => &SCHEMES,
        own => own,
    };
    let fits = |scheme: &u16| match scheme {
        0x81a..=0x81c => settings.newest == Version::Tls13,
        own if lattice::has(*own) => settings.newest == Version::Tls13,
        // No signature with SHA-1 is good enough for anything.
        0x201 | 0x203 => false,
        0x303 | 0x301 => settings.oldest <= Version::Tls12,
        _ => true,
    };
    own.iter().copied().filter(fits).collect()
}

/// What this client offers.
pub(super) struct Offer<'a> {
    pub(super) host: &'a [u8],
    pub(super) protocols: &'a [&'a [u8]],
    pub(super) modern: bool,
    /// Whether TLS 1.2, or what came before it, is on offer.
    pub(super) older: bool,
    /// Which lists to keep to.
    pub(super) settings: &'a Settings<'a>,
    pub(super) groups: &'a [u16],
    pub(super) schemes: &'a [u16],
    /// Section 4.1.2: an echo of this makes TLS 1.3 look like a resumption
    /// to devices that know only TLS 1.2 (appendix D.4). The number of a
    /// session of TLS 1.2 has to be here instead. QUIC leaves it empty (RFC
    /// 9001 section 8.4).
    pub(super) session: Vec<u8>,
    /// The transport parameters of QUIC (RFC 9001 section 8.2).
    pub(super) parameters: Option<&'a [u8]>,
    /// The ticket to use, and whether data follows at once.
    pub(super) ticket: Option<(&'a Session, bool)>,
}
/// The extension with those (RFC 9001 section 8.2).
pub(super) const PARAMETERS: u16 = 0x39;
impl Offer<'_> {
    pub(super) fn message(&self, secrets: &Secrets, random: &[u8; 32]) -> io::Result<Vec<u8>> {
        let host = self.host;
        ensure((1..=253).contains(&host.len()) && host.is_ascii() && !host.contains(&0))?;
        let newest = self.settings.newest;
        let mut hello = vec![3, newest.minor()];
        hello.extend(random);
        hello.extend(sized(1, &self.session));
        // Without instructions for AES, ChaCha20 is many times as fast.
        let swift = bu_sys::aes::ready();
        let mut modern = MODERN.to_vec();
        modern.retain(|suite| self.modern && self.settings.takes(suite.id));
        let mut older: Vec<Suite> = self.settings.older().copied().collect();
        older.retain(|_| self.older);
        for list in [&mut modern, &mut older] {
            list.sort_by_key(|suite| !swift && suite.kind != Kind::ChaCha);
        }
        let suites = [modern, older].concat();
        let mut suites: Vec<u16> = suites.iter().map(|suite| suite.id).collect();
        // Those of a list go out in its order.
        if !self.settings.suites.is_empty() {
            let own = std::mem::take(&mut suites);
            suites = self.settings.suites.to_vec();
            suites.retain(|id| own.contains(id));
            suites.sort_by_key(|id| MODERN.iter().all(|suite| suite.id != *id));
        }
        // Whether any of them has a use for a curve (RFC 8422 section 4).
        let curves = self.modern || {
            let mut own = OLDER.iter().filter(|suite| suites.contains(&suite.id));
            !self.groups.is_empty() && own.any(|suite| matches!(suite.by, By::Ecdsa | By::Curve))
        };
        let suites: Vec<u8> = suites.iter().flat_map(|id| id.to_be_bytes()).collect();
        if suites.is_empty() {
            return Err(Fault::NoSuite.into());
        }
        hello.extend(sized(2, &suites));
        hello.extend([1, 0]);
        let mut ext = Vec::new();
        let codes = |list: &[u16]| {
            let list: Vec<u8> = list.iter().flat_map(|code| code.to_be_bytes()).collect();
            sized(2, &list)
        };
        if self.older {
            // No renegotiation so far (RFC 5746).
            ext.extend(extension(0xff01, &[0]));
        }
        if address(host).is_none() && !self.settings.silent {
            // RFC 6066 section 3: a name without its final dot, never an address.
            let mut name = vec![0];
            name.extend(sized(2, host.strip_suffix(b".").unwrap_or(host)));
            ext.extend(extension(0, &sized(2, &name)));
        }
        if let Some(size) = self.settings.fragment() {
            ext.extend(extension(1, &[size]));
        }
        if let Some((name, _)) = self.settings.login.filter(|_| self.older) {
            // Section 2.3 of RFC 5054.
            ensure((1..256).contains(&name.len()))?;
            ext.extend(extension(12, &sized(1, name)));
        }
        if self.older && curves {
            // Uncompressed points (RFC 8422).
            ext.extend(extension(11, &[1, 0]));
        }
        if curves {
            ext.extend(extension(10, &codes(self.groups)));
        }
        if self.settings.status {
            // RFC 6066 section 8: OCSP, with no names and no extensions.
            ext.extend(extension(5, &[1, 0, 0, 0, 0]));
        }
        if !self.protocols.is_empty() {
            let list: Vec<u8> = self.protocols.iter().flat_map(|p| sized(1, p)).collect();
            ext.extend(extension(16, &sized(2, &list)));
        }
        if self.older {
            // The HMAC of CBC over what is encrypted (RFC 7366).
            ext.extend(extension(22, &[]));
            // The extended master secret (RFC 7627).
            ext.extend(extension(23, &[]));
            let ticket = self.settings.session.filter(|own| own.name == self.session);
            let ticket = ticket.map_or(&[][..], |own| &own.ticket);
            if self.settings.tickets || !ticket.is_empty() {
                ext.extend(extension(35, ticket));
            }
        }
        if newest >= Version::Tls12 {
            ext.extend(extension(13, &codes(self.schemes)));
        }
        if self.modern {
            let mut versions = vec![3, 4];
            for own in [Version::Tls12, Version::Tls11, Version::Tls10] {
                if self.older && own >= self.settings.oldest {
                    versions.extend([3, own.minor()]);
                }
            }
            ext.extend(extension(43, &sized(1, &versions)));
            // A ticket counts only together with a key exchange (section 4.2.9).
            ext.extend(extension(45, &[1, 1]));
            ext.extend(extension(51, &sized(2, &secrets.shares())));
        }
        if let Some(parameters) = self.parameters {
            ext.extend(extension(PARAMETERS, parameters));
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
    /// With TLS 1.3, which is in an extension, this is 1.2.
    pub(super) version: Version,
    pub(super) random: &'a [u8],
    pub(super) session: &'a [u8],
    pub(super) suite: u16,
    pub(super) extensions: Vec<(u16, &'a [u8])>,
}
impl<'a> Reply<'a> {
    pub(super) fn parse(mut body: &'a [u8]) -> io::Result<Self> {
        let version = match number(&mut body, 2)? {
            0x303 => Version::Tls12,
            0x302 => Version::Tls11,
            0x301 => Version::Tls10,
            0x300 => return Err(invalid("the server has no TLS")),
            _ => return Err(invalid("invalid TLS version")),
        };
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
            version,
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
        ensure(self.session == session && self.version == Version::Tls12)?;
        ensure(self.extensions.contains(&(43, &[3, 4])))?;
        let suite = MODERN.into_iter().find(|suite| suite.id == self.suite);
        suite.ok_or_else(|| invalid("unsupported TLS suite"))
    }
    /// The suite of a reply with TLS 1.2 or an older version.
    pub(super) fn older_suite(&self) -> io::Result<Suite> {
        let suite = OLDER.into_iter().find(|suite| suite.id == self.suite);
        let suite = suite.and_then(|suite| suite.under(self.version));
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
                retry.group = Some(number(&mut rest, 2)? as u16);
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
            Some(_) => ext.extend(extension(kind, &sized(2, &secrets.shares()))),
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
