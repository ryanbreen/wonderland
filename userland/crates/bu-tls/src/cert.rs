//! TLS server identity, for both versions. Check proof of possession
//! independently of the caller's policy on path and hostname verification
//! (RFC 8446 §4.4.3, and RFC 5246 §7.4.3 for the key exchange of TLS 1.2).
mod der;
mod describe;
mod name;
mod path;
mod revoked;
mod signature;
mod status;
mod store;
#[cfg(test)]
pub(crate) mod tests;

use crate::Reason;
pub(crate) use der::Der;
pub use describe::Sheet;
pub use name::Naming;
pub(crate) use path::{refusal, text};
pub use revoked::Revocations;
use signature::Algorithm;
pub(crate) use signature::{pkcs1, pss, Key};
pub(crate) use status::status;
pub use status::Status;
use std::io;
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(not(target_os = "macos"))]
pub(crate) use store::anchors;
pub(crate) use store::{blocks, collect, decode, import, load, texts};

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
    Roots(&'a [Vec<u8>], Option<&'a Revocations>),
    /// The operating system, which knows more than a list of authorities.
    #[cfg(target_os = "macos")]
    System(Option<&'a Revocations>),
    Anyone,
}

fn untrusted(reason: Reason) -> io::Error {
    crate::Fault::Untrusted(reason).into()
}
fn leaf(chain: &[Vec<u8>]) -> io::Result<Certificate<'_>> {
    let leaf = chain.first().and_then(|der| Certificate::parse(der));
    leaf.ok_or_else(|| untrusted(Reason::Form))
}
/// Check that the server has the key of its certificate.
pub(crate) fn proven(chain: &[Vec<u8>], proof: &Proof<'_>) -> io::Result<()> {
    let leaf = leaf(chain)?;
    let older = !proof.modern;
    let algorithm = match (proof.scheme, leaf.key) {
        (0x0403, Key::Ec(key)) if older || key.len() == 65 => Algorithm::Ec(256),
        (0x0503, Key::Ec(key)) if older || key.len() == 97 => Algorithm::Ec(384),
        (0x0804, _) => Algorithm::Pss(256),
        (0x0805, _) => Algorithm::Pss(384),
        (0x0806, _) => Algorithm::Pss(512),
        (0x0401, _) if older => Algorithm::Pkcs1(256),
        (0x0501, _) if older => Algorithm::Pkcs1(384),
        (0x0601, _) if older => Algorithm::Pkcs1(512),
        _ => return Err(crate::invalid("unsupported signature of the server")),
    };
    if !leaf.key.verifies(algorithm, proof.message, proof.signature) {
        return Err(crate::invalid("the server's signature is wrong"));
    }
    Ok(())
}
/// Check that someone who counts vouches for the certificate of the server, and
/// return the certificates from there up to that one.
pub(crate) fn trusted(
    chain: &[Vec<u8>],
    (host, unnamed): (&[u8], bool),
    judge: Judge,
) -> io::Result<Vec<Vec<u8>>> {
    let leaf = leaf(chain)?;
    if !matches!(judge, Judge::Anyone) {
        let now = now()?;
        let found = match judge {
            Judge::Roots(anchors, lists) => path::judge(chain, anchors, lists, now),
            #[cfg(target_os = "macos")]
            // The system tells no path, and so no one to answer for a list.
            Judge::System(Some(_)) => Err(3),
            #[cfg(target_os = "macos")]
            Judge::System(None) => {
                let name = match crate::address(host) {
                    Some(ip) => ip.to_string(),
                    None => String::from_utf8_lossy(host).into_owned(),
                };
                let trusted = !leaf.matches(host)
                    || bu_sys::system_trusts(chain, name.strip_suffix('.').unwrap_or(&name))?;
                let trouble = || match verdict(chain, now) {
                    _ if now < leaf.start => 9,
                    _ if now > leaf.end => 10,
                    code => code,
                };
                trusted.then(|| path::line(chain)).ok_or_else(trouble)
            }
            Judge::Anyone => Ok(Vec::new()),
        };
        let path = found.map_err(|code| untrusted(Reason::Path(code)))?;
        if !unnamed && !leaf.matches(host) {
            return Err(untrusted(Reason::Name));
        }
        return Ok(path);
    }
    Ok(path::line(chain))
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
pub(crate) fn verdict(chain: &[Vec<u8>], now: i64) -> u8 {
    path::judge(chain, &[], None, now).map_or_else(|code| code, |_| path::FINE)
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
    /// Whether it can be that of a server, or lead to one.
    server: bool,
    /// Whether it can sign the status of others.
    responds: bool,
    /// It limits itself in a way that is unknown here.
    strange: bool,
    /// Where the lists are that could revoke it.
    points: Option<&'a [u8]>,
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
            server: true,
            responds: false,
            strange: false,
            points: None,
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
                    let mut server = false;
                    while eku.peek().is_some() {
                        match eku.oid()? {
                            b"\x2b\x06\x01\x05\x05\x07\x03\x01" | b"\x55\x1d\x25\x00" => {
                                server = true;
                            }
                            b"\x2b\x06\x01\x05\x05\x07\x03\x09" => self.responds = true,
                            _ => {}
                        }
                    }
                    self.server &= server;
                }
                [85, 29, 17] => self.san = Some(Der::sequence(value)?.0),
                [85, 29, 31] => self.points = Some(Der::sequence(value)?.0),
                [85, 29, 30 | 33 | 36 | 54] => self.strange = true,
                _ if critical => self.strange = true,
                _ => {}
            }
        }
        Some(())
    }
}

const RSA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01";
fn optional_null(mut params: Der<'_>) -> Option<()> {
    if params.peek().is_some() && !params.read(5)?.is_empty() {
        return None;
    }
    params.end()
}

/// Whether a key is shorter than what this client accepts.
fn key_weak(own: &Certificate) -> bool {
    matches!(own.key, Key::Rsa(n, _) if 8 * n.len() < 2048)
}
fn public_key(mut spki: Der<'_>) -> Option<Key<'_>> {
    let mut algorithm = spki.seq()?;
    let data = spki.aligned_bits()?;
    spki.end()?;
    match algorithm.oid()? {
        b"\x2a\x86\x48\xce\x3d\x02\x01" => {
            // RFC 5480 §2.1.1.1. Bind each curve OID to its point width.
            let width = match algorithm.oid()? {
                b"\x2a\x86\x48\xce\x3d\x03\x01\x07" => 65,
                b"\x2b\x81\x04\x00\x22" => 97,
                _ => return None,
            };
            if data.len() != width || data[0] != 4 {
                return None;
            }
            algorithm.end()?;
            Some(Key::Ec(data))
        }
        b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01" => {
            optional_null(algorithm)?;
            let mut rsa = Der::sequence(data)?;
            let n = rsa.integer()?;
            let e = rsa.number()?;
            rsa.end()?;
            Some(Key::Rsa(n, e))
        }
        _ => None,
    }
}

fn sha2(mut id: Der<'_>) -> Option<usize> {
    let bits = match id
        .oid()?
        .strip_prefix(b"\x60\x86\x48\x01\x65\x03\x04\x02")?
    {
        [1] => 256,
        [2] => 384,
        [3] => 512,
        _ => return None,
    };
    optional_null(id)?;
    Some(bits)
}

fn signature_algorithm(mut alg: Der<'_>) -> Option<Algorithm> {
    let oid = alg.oid()?;
    if let Some(suffix) = oid.strip_prefix(b"\x2a\x86\x48\xce\x3d\x04\x03") {
        alg.end()?;
        return Some(Algorithm::Ec(match suffix {
            [2] => 256,
            [3] => 384,
            [4] => 512,
            _ => return None,
        }));
    }
    match oid.strip_prefix(RSA)? {
        [10] => {
            let mut params = alg.seq()?;
            alg.end()?;
            let bits = sha2(Der::sequence(params.read(0xa0)?)?)?;
            let mut mgf = Der::sequence(params.read(0xa1)?)?;
            if mgf.oid()?.strip_prefix(RSA)? != [8] || sha2(mgf.seq()?)? != bits {
                return None;
            }
            mgf.end()?;
            let mut salt = Der(params.read(0xa2)?);
            if salt.number()? as usize != bits / 8 {
                return None;
            }
            salt.end()?;
            params.end()?;
            Some(Algorithm::Pss(bits))
        }
        suffix => {
            optional_null(alg)?;
            Some(Algorithm::Pkcs1(match suffix {
                [11] => 256,
                [12] => 384,
                [13] => 512,
                _ => return None,
            }))
        }
    }
}
