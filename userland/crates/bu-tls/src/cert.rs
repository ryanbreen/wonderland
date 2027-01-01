//! TLS server identity, for both versions. Check proof of possession
//! independently of the caller's policy on path and hostname verification
//! (RFC 8446 §4.4.3, and RFC 5246 §7.4.3 for the key exchange of TLS 1.2).
#[cfg(test)]
mod damaged;
pub mod describe;
pub mod examine;
pub mod form;
mod name;
pub mod objects;
mod path;
mod revoked;
mod status;
mod store;
#[cfg(test)]
pub(crate) mod tests;
pub mod view;

use crate::{Doubts, Reason};
pub(crate) use bu_cipher::der::Der;
use bu_cipher::quantum::Set;
use bu_cipher::pss::{self, Terms};
pub(crate) use bu_cipher::signature::{Algorithm, Key};
pub use describe::{printable, Card, Sheet};
pub use name::Naming;
pub(crate) use path::{refusal, text, Rules};
pub use revoked::Revocations;
pub(crate) use status::status;
pub use status::{Answer, Inquiry, Status};
use std::cell::Cell;
use std::io;
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(not(target_os = "macos"))]
pub(crate) use store::anchors;
pub(crate) use store::{collect, import};

/// The key of the certificate of the peer or of a client.
pub(crate) fn leaf_key(raw: &[u8]) -> Option<Key<'_>> {
    Some(Certificate::parse(raw)?.key)
}

/// The SubjectPublicKeyInfo of the first certificate of a chain that passed.
pub(crate) fn public_key_info(chain: &[Vec<u8>]) -> Vec<u8> {
    let leaf = chain.first().and_then(|der| Certificate::parse(der));
    leaf.map_or(Vec::new(), |leaf| leaf.info.to_vec())
}

/// What the server signed, and how.
pub(crate) struct Proof<'a> {
    /// TLS 1.3 ties each curve to one hash and has no PKCS #1 v1.5.
    pub(crate) modern: bool,
    pub(crate) scheme: u16,
    pub(crate) message: &'a [u8],
    pub(crate) signature: &'a [u8],
}

/// Who decides if a server is the one asked for.
#[derive(Clone, Copy)]
pub(crate) enum Judge<'a> {
    /// These authorities, and the lists of what they revoked.
    Roots(&'a crate::Authorities, Option<&'a Revocations>),
    /// The operating system, which knows more than a list of authorities.
    #[cfg(target_os = "macos")]
    System(Option<&'a Revocations>),
    Anyone,
    /// This one, whose doubts go here instead of ending the connection.
    Noted(&'a Judge<'a>, &'a Cell<Doubts>),
}

fn untrusted(reason: Reason) -> io::Error {
    crate::Fault::Untrusted(reason).into()
}
fn leaf(chain: &[Vec<u8>]) -> io::Result<Certificate<'_>> {
    let leaf = chain.first().and_then(|der| Certificate::parse(der));
    leaf.ok_or_else(|| untrusted(Reason::Form))
}
/// The group of the server's key, if it is an elliptic curve, or 0 for one that
/// TLS 1.2 is never offered here.
pub(crate) fn group(chain: &[Vec<u8>]) -> Option<u16> {
    use crate::ec::Name::*;
    match leaf_key(chain.first()?)? {
        Key::Ec(P256, _) => Some(23),
        Key::Ec(P384, _) => Some(24),
        Key::Ec(P521, _) => Some(25),
        Key::Ec(..) => Some(0),
        _ => None,
    }
}
/// Whether a signature scheme goes with the suites that name ECDSA (RFC 8422
/// section 2.10).
pub(crate) fn curved(scheme: u16) -> bool {
    matches!(scheme, 0x303 | 0x403 | 0x503 | 0x603 | 0x807 | 0x808)
}
/// What a signature scheme means for a key, or None where the two do not go
/// together (RFC 8446 section 4.2.3, RFC 5246 section 7.4.1.4.1, and RFC 8734).
pub(crate) fn fitting(scheme: u16, key: &Key, modern: bool) -> Option<Algorithm> {
    use crate::ec::Name::*;
    use crate::edwards::Name::*;
    Some(match (scheme, key) {
        // TLS 1.3 ties each curve to one hash.
        (0x403, Key::Ec(curve, _)) if !modern || *curve == P256 => Algorithm::Ec(256),
        (0x503, Key::Ec(curve, _)) if !modern || *curve == P384 => Algorithm::Ec(384),
        (0x603, Key::Ec(curve, _)) if !modern || *curve == P521 => Algorithm::Ec(512),
        (0x81a, Key::Ec(Brainpool256, _)) if modern => Algorithm::Ec(256),
        (0x81b, Key::Ec(Brainpool384, _)) if modern => Algorithm::Ec(384),
        (0x81c, Key::Ec(Brainpool512, _)) if modern => Algorithm::Ec(512),
        (0x303, Key::Ec(..)) if !modern => Algorithm::Ec(224),
        (0x807, Key::Edwards(Ed25519, _)) => Algorithm::Edwards(Ed25519),
        (0x808, Key::Edwards(Ed448, _)) => Algorithm::Edwards(Ed448),
        (0x804, Key::Rsa(..)) => Algorithm::Pss(Terms::usual(256)),
        (0x805, Key::Rsa(..)) => Algorithm::Pss(Terms::usual(384)),
        (0x806, Key::Rsa(..)) => Algorithm::Pss(Terms::usual(512)),
        (0x809, Key::Pss(_, _, only)) => Algorithm::Pss(limited(256, *only)?),
        (0x80a, Key::Pss(_, _, only)) => Algorithm::Pss(limited(384, *only)?),
        (0x80b, Key::Pss(_, _, only)) => Algorithm::Pss(limited(512, *only)?),
        // TLS 1.3 has no PKCS #1 v1.5.
        (0x301, Key::Rsa(..)) if !modern => Algorithm::Pkcs1(224),
        (0x401, Key::Rsa(..)) if !modern => Algorithm::Pkcs1(256),
        (0x501, Key::Rsa(..)) if !modern => Algorithm::Pkcs1(384),
        (0x601, Key::Rsa(..)) if !modern => Algorithm::Pkcs1(512),
        _ if modern => return crate::lattice::fitting(scheme, key),
        _ => return None,
    })
}
/// What a scheme with this hash means for a key for RSASSA-PSS alone. The scheme has one hash for
/// the text and the mask, and a salt as long as that (RFC 8446 section 4.2.3). A key whose limits
/// forbid one of the three does not go with it.
fn limited(hash: usize, only: Option<Terms>) -> Option<Terms> {
    let own = Terms::usual(hash);
    only.is_none_or(|only| only.allow(own)).then_some(own)
}
/// The modulus and the exponent of a server's RSA key that can encrypt. An
/// exponent of 1 would leave the text as it is, and no key has an even one (RFC
/// 8017 section 3.1).
pub(crate) fn rsa_key(chain: &[Vec<u8>]) -> Option<(&[u8], &[u8])> {
    match leaf_key(chain.first()?)? {
        Key::Rsa(n, e) => {
            let zeros = n.iter().take_while(|b| **b == 0).count();
            let n = &n[zeros..];
            bu_cipher::signature::sound(n, e).then_some((n, e))
        }
        _ => None,
    }
}
/// Put the issuers of the first certificate right after it, each behind the one
/// that it signed. What is left keeps its order.
pub(crate) fn line_up(chain: &mut [Vec<u8>]) {
    for at in 1..chain.len() {
        let Some(last) = Certificate::parse(&chain[at - 1]) else {
            return;
        };
        let named = |raw: &&Vec<u8>, signed: bool| {
            let own = Certificate::parse(raw).filter(|own| own.subject == last.issuer);
            own.is_some_and(|own| !signed || last.signed_by(&own))
        };
        let rest = || chain[at..].iter();
        // An authority can have several certificates with one name.
        let found = rest().position(|raw| named(&raw, true));
        let Some(next) = found.or_else(|| rest().position(|raw| named(&raw, false))) else {
            return;
        };
        chain[at..=at + next].rotate_right(1);
    }
}
/// Check that the server has the key of its certificate.
pub(crate) fn proven(chain: &[Vec<u8>], proof: &Proof<'_>) -> io::Result<()> {
    let leaf = leaf(chain)?;
    let algorithm = fitting(proof.scheme, &leaf.key, proof.modern);
    let algorithm =
        algorithm.ok_or_else(|| crate::invalid("unsupported signature of the server"))?;
    if !leaf.key.made(algorithm, proof.message, proof.signature) {
        return Err(crate::invalid("the server's signature is wrong"));
    }
    Ok(())
}
/// What a key signs with before TLS 1.2, which leaves no choice: SHA-1 on a curve, and MD5 and
/// SHA-1 together with RSA (RFC 2246 section 4.7 and RFC 8422 section 5.10).
pub(crate) fn of_old(key: &Key) -> Option<Algorithm> {
    match key {
        Key::Ec(..) => Some(Algorithm::Ec(160)),
        Key::Rsa(..) => Some(Algorithm::Pkcs1(crate::PAIR)),
        _ => None,
    }
}
/// Check such a signature of a server, whose suite asks for a key on a curve or not.
pub(crate) fn proven_of_old(
    chain: &[Vec<u8>],
    curved: bool,
    message: &[u8],
    signature: &[u8],
) -> io::Result<()> {
    let leaf = leaf(chain)?;
    crate::ensure(curved == matches!(leaf.key, Key::Ec(..)))?;
    let algorithm = of_old(&leaf.key);
    let algorithm =
        algorithm.ok_or_else(|| crate::invalid("unsupported signature of the server"))?;
    if !leaf.key.made(algorithm, message, signature) {
        return Err(crate::invalid("the server's signature is wrong"));
    }
    Ok(())
}
/// Check that someone who counts vouches for the certificate of the server, and
/// return the certificates from there up to that one. `signs` tells whether the
/// server has to sign with its key.
pub(crate) fn trusted(
    chain: &[Vec<u8>],
    host: &[u8],
    settings: &crate::Settings,
    signs: bool,
    judge: Judge,
) -> io::Result<Vec<Vec<u8>>> {
    trusted_by(now()?, chain, host, settings, signs, judge)
}
/// The same with this clock.
fn trusted_by(
    now: i64,
    chain: &[Vec<u8>],
    host: &[u8],
    settings: &crate::Settings,
    signs: bool,
    judge: Judge,
) -> io::Result<Vec<Vec<u8>>> {
    let dated = |e: &io::Error| match crate::Fault::of(e) {
        Some(crate::Fault::Untrusted(Reason::Path(code @ (9 | 10)))) => Some(code),
        _ => None,
    };
    match trusted_at(now, chain, host, settings, signs, judge) {
        // The clock may be lost. What is known of the time says no more than that.
        Err(early) if settings.since > now && dated(&early) == Some(9) => {
            let known = trusted_at(settings.since, chain, host, settings, signs, judge);
            known.map_err(|e| if dated(&e).is_some() { early } else { e })
        }
        found => found,
    }
}
fn trusted_at(
    now: i64,
    chain: &[Vec<u8>],
    host: &[u8],
    settings: &crate::Settings,
    signs: bool,
    judge: Judge,
) -> io::Result<Vec<Vec<u8>>> {
    let leaf = leaf(chain)?;
    let (judge, doubts) = match judge {
        Judge::Anyone => return Ok(path::line(chain)),
        Judge::Noted(Judge::Anyone, _) => return Ok(path::line(chain)),
        Judge::Noted(judge, doubts) => (*judge, Some(doubts)),
        judge => (judge, None),
    };
    let strict = doubts.is_some();
    let named = settings.unnamed || leaf.matches(host);
    let rules = Rules {
        now,
        short: settings.short,
        strict,
        signs,
        client: false,
    };
    let date = match now {
        _ if now > leaf.end => Some(10),
        _ if now < leaf.start => Some(9),
        _ => None,
    };
    let found = match judge {
        Judge::Roots(own, lists) => own.judge(|anchors| path::judge(chain, anchors, lists, &rules)),
        // The system says no more than that the date is wrong.
        #[cfg(target_os = "macos")]
        Judge::System(_) if strict && date.is_some() => Ok(Vec::new()),
        #[cfg(target_os = "macos")]
        // The system tells no path, and so no one to answer for a list.
        Judge::System(Some(_)) if !strict => Err(3),
        #[cfg(target_os = "macos")]
        Judge::System(lists) => {
            let name = match crate::address(host) {
                Some(ip) => ip.to_string(),
                None => String::from_utf8_lossy(host).into_owned(),
            };
            // A name that does not fit in any way is refused later, by
            // the caller or below, which tells more than the system does.
            let trusted = !leaf.naming(host).fits()
                || bu_sys::system_trusts(chain, name.strip_suffix('.').unwrap_or(&name))?;
            let revoked = |lists: &Revocations| {
                let mut all = chain.iter().filter_map(|raw| Certificate::parse(raw));
                all.any(|own| lists.has(&own))
            };
            match trusted {
                true if lists.is_some_and(revoked) => Err(23),
                true => Ok(path::line(chain)),
                false => Err(date.unwrap_or_else(|| verdict(chain, now, settings.short))),
            }
        }
        Judge::Anyone | Judge::Noted(..) => Ok(Vec::new()),
    };
    let Some(doubts) = doubts else {
        let path = found.map_err(|code| untrusted(Reason::Path(code)))?;
        let between = path.len().saturating_sub(2);
        if settings.depth.is_some_and(|most| between > most) {
            return Err(untrusted(Reason::Path(22)));
        }
        return match named {
            true => Ok(path),
            false => Err(untrusted(Reason::Name)),
        };
    };
    let all = Doubts {
        path: found.as_ref().err().map(|code| match code {
            // The date of an issuer, which leaves no one to vouch.
            9 | 10 => 20,
            code => *code,
        }),
        date,
        name: !named,
    };
    doubts.set(all);
    Ok(match found {
        Ok(path) if !all.any() => path,
        _ => path::line(chain),
    })
}
pub(crate) fn now() -> io::Result<i64> {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    Ok(since.map_err(io::Error::other)?.as_secs() as i64)
}
/// What the first certificate of a chain says about the name of a server.
pub(crate) fn naming(chain: &[Vec<u8>], host: &[u8]) -> Naming {
    let leaf = chain.first().and_then(|raw| Certificate::parse(raw));
    leaf.map_or(Naming::Nameless, |leaf| leaf.naming(host))
}

/// What is wrong with a chain when nobody is trusted.
pub(crate) fn verdict(chain: &[Vec<u8>], now: i64, short: bool) -> u8 {
    let rules = Rules {
        now,
        short,
        signs: true,
        ..Rules::default()
    };
    path::judge(chain, &[], None, &rules).map_or_else(|code| code, |_| path::FINE)
}
/// What the chain of a client is worth, as a number of verify(1ssl), where no more than so many
/// authorities may stand between it and one that is trusted. The path to that one comes along.
pub(crate) fn client(
    chain: &[Vec<u8>],
    authorities: &crate::Authorities,
    lists: Option<&Revocations>,
    depth: usize,
) -> io::Result<(u8, Vec<Vec<u8>>)> {
    let rules = Rules {
        now: now()?,
        client: true,
        ..Rules::default()
    };
    let path = authorities.judge(|anchors| path::judge(chain, anchors, lists, &rules));
    Ok(match path {
        Ok(path) if path.len().saturating_sub(2) > depth => (22, Vec::new()),
        Ok(path) => (path::FINE, path),
        Err(code) => (code, Vec::new()),
    })
}
/// The names of the certificates in a file, as they are encoded, and each once.
pub(crate) fn subjects(file: &[u8]) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    import(file, false, &mut all);
    let mut names: Vec<Vec<u8>> = Vec::new();
    for own in all.iter().filter_map(|raw| Certificate::parse(raw)) {
        if !names.iter().any(|name| name == own.subject) {
            names.push(own.subject.to_vec());
        }
    }
    names
}

struct Certificate<'a> {
    raw: &'a [u8],
    signed: &'a [u8],
    serial: &'a [u8],
    algorithm: &'a [u8],
    signature: &'a [u8],
    /// The names, with their tags and lengths.
    issuer: &'a [u8],
    subject: &'a [u8],
    start: i64,
    end: i64,
    key: Key<'a>,
    /// The whole element that holds the key.
    info: &'a [u8],
    /// The bits of the key in it.
    point: &'a [u8],
    san: Option<&'a [u8]>,
    ca: bool,
    limit: u32,
    usage: u8,
    /// Whether it can be that of a server, or lead to one. For the chain of a client, this is
    /// what `asks_in` says.
    fits: bool,
    /// Whether it can be that of a client of TLS.
    asks_in: bool,
    /// Whether it can sign the status of others.
    responds: bool,
    /// It limits itself in a way that is unknown here.
    strange: bool,
    /// Whether 1024 bits are enough for its key.
    short: bool,
    /// Whether SHA-224 is not enough for its signature.
    strict: bool,
    /// Where the lists are that could revoke it.
    points: Option<&'a [u8]>,
    /// The URL of a server that knows its status (RFC 5280 section 4.2.2.1).
    responder: Option<&'a [u8]>,
}

impl<'a> Certificate<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        let mut cert = Der::sequence(raw)?;
        let start = cert.0;
        let mut tbs = cert.seq()?;
        let signed = &start[..start.len() - cert.0.len()];
        let algorithm = cert.seq()?.0;
        let signature = cert.aligned_bits()?;
        cert.end()?;
        let v3 = tbs.peek() == Some(0xa0);
        if v3 && tbs.read(0xa0)? != [2, 1, 2] {
            return None;
        }
        let serial = tbs.read(2)?;
        if tbs.seq()?.0 != algorithm {
            return None;
        }
        let (issuer, names) = tbs.element(48)?;
        if names.is_empty() {
            return None;
        }
        let mut validity = tbs.seq()?;
        let start = validity.time()?;
        let end = validity.time()?;
        validity.end()?;
        let subject = tbs.element(48)?.0;
        let (info, inside) = tbs.element(48)?;
        let key = public_key(Der(inside))?;
        let mut inside = Der(inside);
        inside.seq()?;
        let point = inside.aligned_bits()?;
        let mut c = Self {
            raw,
            signed,
            serial,
            algorithm,
            signature,
            issuer,
            subject,
            start,
            end,
            key,
            info,
            point,
            san: None,
            ca: false,
            limit: u32::MAX,
            usage: 255,
            fits: true,
            asks_in: true,
            responds: false,
            strange: false,
            short: false,
            strict: false,
            points: None,
            responder: None,
        };
        if v3 && tbs.peek() == Some(0xa3) {
            c.extensions(Der::sequence(tbs.read(0xa3)?)?)?;
        }
        tbs.end()?;
        Some(c)
    }

    // RFC 5280 §4.2. Fail closed for unsupported critical extensions, and
    // constraints even if a non-conforming issuer marks them noncritical.
    fn extensions(&mut self, mut entries: Der<'a>) -> Option<()> {
        let mut seen = Vec::new();
        while entries.peek().is_some() {
            let mut ext = entries.seq()?;
            let oid = ext.oid()?;
            if seen.len() >= 128 || seen.contains(&oid) {
                return None;
            }
            seen.push(oid);
            let critical = ext.flag()?;
            let value = ext.read(4)?;
            ext.end()?;
            match oid {
                [85, 29, 19] => {
                    let mut bc = Der::sequence(value)?;
                    self.ca = bc.flag()?;
                    if self.ca && bc.peek().is_some() {
                        self.limit = bc.number()?;
                    }
                    bc.end()?;
                }
                [85, 29, 15] => {
                    let mut usage = Der(value);
                    let bits = usage.read(3)?;
                    usage.end()?;
                    if !(2..=3).contains(&bits.len())
                        || bits[0] > 7
                        || bits.last()? & ((1u8 << bits[0]) - 1) != 0
                    {
                        return None;
                    }
                    self.usage = bits[1];
                }
                [85, 29, 37] => {
                    let mut eku = Der::sequence(value)?;
                    let (mut server, mut client) = (false, false);
                    while eku.peek().is_some() {
                        match eku.oid()? {
                            b"\x2b\x06\x01\x05\x05\x07\x03\x01" | b"\x55\x1d\x25\x00" => {
                                server = true;
                            }
                            b"\x2b\x06\x01\x05\x05\x07\x03\x02" => client = true,
                            b"\x2b\x06\x01\x05\x05\x07\x03\x09" => self.responds = true,
                            _ => {}
                        }
                    }
                    (self.fits, self.asks_in) = (server, client);
                }
                [85, 29, 17] => self.san = Some(Der::sequence(value)?.0),
                [85, 29, 31] => self.points = Some(Der::sequence(value)?.0),
                b"\x2b\x06\x01\x05\x05\x07\x01\x01" => {
                    self.responder = responder(value);
                }
                [85, 29, 30 | 33 | 36 | 54] => self.strange = true,
                _ if critical => self.strange = true,
                _ => {}
            }
        }
        Some(())
    }
}

/// The first URL among the ways to information about an authority that is for OCSP.
fn responder(value: &[u8]) -> Option<&[u8]> {
    let mut ways = Der::sequence(value)?;
    std::iter::from_fn(|| ways.seq()).find_map(|mut way| {
        let is_it = way.oid()? == b"\x2b\x06\x01\x05\x05\x07\x30\x01";
        way.read(0x86).filter(|_| is_it)
    })
}

const RSA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01";
fn optional_null(mut params: Der<'_>) -> Option<()> {
    if params.peek().is_some() && !params.read(5)?.is_empty() {
        return None;
    }
    params.end()
}

fn public_key(mut spki: Der<'_>) -> Option<Key<'_>> {
    let mut algorithm = spki.seq()?;
    let data = spki.aligned_bits()?;
    spki.end()?;
    match algorithm.oid()? {
        b"\x2a\x86\x48\xce\x3d\x02\x01" => {
            // Bind each curve to the width of its points.
            let curve = crate::ec::Name::of(algorithm.oid()?)?;
            if data.len() != 1 + 2 * curve.size() || data[0] != 4 {
                return None;
            }
            algorithm.end()?;
            Some(match curve {
                // TLS signs nothing with these here, and no authority with one counts for it.
                crate::ec::Name::Sm2 => Key::Sm2(data),
                _ => Key::Ec(curve, data),
            })
        }
        b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01" => {
            optional_null(algorithm)?;
            let (n, e) = modulus(data)?;
            Some(Key::Rsa(n, e))
        }
        pss::OID => {
            // Without parameters it is for each hash (RFC 4055 section 3.1).
            let only = match algorithm.peek() {
                Some(_) => Some(Terms::read(algorithm.seq()?)?),
                None => None,
            };
            algorithm.end()?;
            let (n, e) = modulus(data)?;
            Some(Key::Pss(n, e, only))
        }
        b"\x2a\x86\x48\xce\x38\x04\x01" => {
            // Keys without the three numbers have those of their issuer, which nothing here does.
            let mut group = algorithm.seq()?;
            algorithm.end()?;
            let (p, q, g) = (group.integer()?, group.integer()?, group.integer()?);
            group.end()?;
            let mut own = Der(data);
            let y = own.integer()?;
            own.end()?;
            Some(Key::Dsa(bu_cipher::dsa::Key { p, q, g, y }))
        }
        oid => {
            if let Some(set) = Set::of(oid) {
                algorithm.end()?;
                return set.holds(data).then_some(Key::Quantum(set, data));
            }
            let curve = crate::edwards::Name::of(oid)?;
            algorithm.end()?;
            (data.len() == curve.size()).then_some(Key::Edwards(curve, data))
        }
    }
}
/// RSAPublicKey (RFC 8017 appendix A.1.1).
fn modulus(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut rsa = Der::sequence(raw)?;
    let own = (rsa.integer()?, rsa.integer()?);
    rsa.end()?;
    Some(own)
}

/// The digest of a certificate that names the end of a connection (`tls-server-end-point` of
/// RFC 5929 section 4.1). The certificate's own signature tells the hash.
pub fn endpoint(certificate: &[u8]) -> Option<Vec<u8>> {
    let mut parts = Der::sequence(certificate)?;
    parts.seq()?;
    let algorithm = parts.seq()?;
    let hash = match signature_algorithm(algorithm) {
        // RFC 5929 names no hash for those that hash by themselves.
        Some(own) => own.bits()?,
        // MD5 and SHA-1 count as SHA-256.
        None => match { algorithm }.oid()? {
            [own @ .., 4 | 5] if own == RSA => 256,
            b"\x2a\x86\x48\xce\x3d\x04\x01" => 256,
            _ => return None,
        },
    };
    let hash = match hash {
        224 => "sha224",
        256 => "sha256",
        384 => "sha384",
        _ => "sha512",
    };
    let mut digest = bu_hash::new(hash, None)?;
    digest.update(certificate);
    Some(digest.finish())
}
fn signature_algorithm(mut alg: Der<'_>) -> Option<Algorithm> {
    let oid = alg.oid()?;
    if let Some(suffix) = oid.strip_prefix(b"\x2a\x86\x48\xce\x3d\x04\x03") {
        alg.end()?;
        return Some(Algorithm::Ec(match suffix {
            [1] => 224,
            [2] => 256,
            [3] => 384,
            [4] => 512,
            _ => return None,
        }));
    }
    if let Some(curve) = crate::edwards::Name::of(oid) {
        alg.end()?;
        return Some(Algorithm::Edwards(curve));
    }
    if let Some(set) = Set::of(oid).filter(|own| own.signs()) {
        alg.end()?;
        return Some(Algorithm::Quantum(set));
    }
    match oid.strip_prefix(RSA)? {
        [10] => {
            let params = alg.seq()?;
            alg.end()?;
            // One with SHA-1 or SHA-224 vouches for nothing. Which digest makes the mask, and how
            // long the salt is, does not matter for that (RFC 8017 section 9.1).
            let own = Terms::read(params).filter(|own| own.hash >= 256)?;
            Some(Algorithm::Pss(own))
        }
        suffix => {
            optional_null(alg)?;
            Some(Algorithm::Pkcs1(match suffix {
                [11] => 256,
                [12] => 384,
                [13] => 512,
                [14] => 224,
                _ => return None,
            }))
        }
    }
}
