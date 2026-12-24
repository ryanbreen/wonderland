//! A client's certificate and private key (RFC 5280, RFC 5958, RFC 5915, and
//! RFC 8017 appendix A.1.2), and the signature that proves they belong
//! together.
use super::cert::{blocks, decode, fitting, leaf_key, pkcs1, pss, roomy, texts};
use super::cert::{Algorithm, Der, Key};
use super::*;

/// What a client answers with when a server asks for its certificate.
pub struct Identity {
    /// The client's own certificate first, then those that lead to its issuer.
    pub(super) chain: Vec<Vec<u8>>,
    key: Private,
}
enum Private {
    Curve(ec::Name, Box<dyn ec::Scalar>),
    /// A curve of RFC 8032, and the seed.
    Edwards(edwards::Name, Vec<u8>),
    Rsa(rsa::Private),
}

/// Why a certificate or a key is of no use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityError {
    Certificate,
    Key,
    /// The key needs a password.
    Encrypted,
    /// The key is not the one in the certificate.
    Mismatch,
}
impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Certificate => "no usable certificate",
            Self::Key => "no usable private key",
            Self::Encrypted => "the private key is encrypted",
            Self::Mismatch => "the private key does not belong to the certificate",
        })
    }
}
impl std::error::Error for IdentityError {}

impl Private {
    fn curve(oid: &[u8], scalar: &[u8]) -> Option<Self> {
        let name = ec::Name::of(oid)?;
        Some(Self::Curve(name, name.key(scalar)?))
    }
    /// ECPrivateKey (RFC 5915 section 3). `oid` names the curve when the
    /// structure around it did.
    fn sec1(raw: &[u8], oid: Option<&[u8]>) -> Option<Self> {
        let mut seq = Der::sequence(raw)?;
        if seq.number()? != 1 {
            return None;
        }
        let scalar = seq.read(4)?;
        let own = match seq.peek() {
            Some(0xa0) => Some(Der(seq.read(0xa0)?).oid()?),
            _ => None,
        };
        if oid.is_some() && own.is_some() && oid != own {
            return None;
        }
        Self::curve(own.or(oid)?, scalar)
    }
    /// RSAPrivateKey (RFC 8017 appendix A.1.2) with two primes.
    fn pkcs1(raw: &[u8]) -> Option<Self> {
        let mut seq = Der::sequence(raw)?;
        if seq.read(2)? != [0] {
            return None;
        }
        let n = seq.integer()?;
        let e = seq.number()?;
        let d = seq.integer()?;
        rsa::Private::new(n, e, d).map(Self::Rsa)
    }
    /// PrivateKeyInfo (RFC 5208 section 5).
    fn pkcs8(raw: &[u8]) -> Option<Self> {
        let mut seq = Der::sequence(raw)?;
        if !matches!(seq.read(2)?, [0 | 1]) {
            return None;
        }
        let mut algorithm = seq.seq()?;
        let key = seq.read(4)?;
        match algorithm.oid()? {
            b"\x2a\x86\x48\xce\x3d\x02\x01" => Self::sec1(key, Some(algorithm.oid()?)),
            // The last byte tells a key for PSS alone from one for each use.
            b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01" | b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0a" => {
                Self::pkcs1(key)
            }
            oid => {
                // RFC 8410 section 7.
                let name = edwards::Name::of(oid)?;
                let mut key = Der(key);
                let seed = key.read(4)?;
                key.end()?;
                (seed.len() == name.size()).then(|| Self::Edwards(name, seed.to_vec()))
            }
        }
    }
    fn der(raw: &[u8]) -> Option<Self> {
        Self::pkcs8(raw)
            .or_else(|| Self::sec1(raw, None))
            .or_else(|| Self::pkcs1(raw))
    }
    /// The first key of a file. Only PEM tells that a key has a password.
    fn read(text: &[u8], ask: Ask) -> std::result::Result<Self, IdentityError> {
        if text.first() == Some(&48) {
            return Self::der(text).ok_or(IdentityError::Key);
        }
        let texts = texts(text).into_iter();
        let own = texts.filter(|(label, _)| label.ends_with(b"PRIVATE KEY"));
        let (label, body) = own.take(1).next().ok_or(IdentityError::Key)?;
        let raw = decode(body);
        // The older formats put fields about the cipher in the block.
        let older = body.windows(9).any(|part| part == b"DEK-Info:");
        let raw = if label == b"ENCRYPTED PRIVATE KEY" || older {
            let password = ask().ok_or(IdentityError::Encrypted)?;
            match raw {
                Some(raw) => locked::key(&raw, &password, &locked::wide(&password)).ok(),
                None => locked::older(body, &password).ok(),
            }
        } else {
            raw
        };
        raw.and_then(|raw| Self::der(&raw))
            .ok_or(IdentityError::Key)
    }
    fn fits(&self, key: Key) -> bool {
        match (self, key) {
            (Self::Curve(name, own), Key::Ec(other, point)) => {
                *name == other && own.public() == point
            }
            (Self::Edwards(name, seed), Key::Edwards(other, point)) => {
                *name == other && name.public(seed) == point
            }
            (Self::Rsa(own), Key::Rsa(n, e) | Key::Pss(n, e, _)) => own.public() == (n, e),
            _ => false,
        }
    }
}

/// What gives the password of a key.
type Ask<'a> = &'a mut dyn FnMut() -> Option<Vec<u8>>;

impl Identity {
    /// Read PEM or DER files. The key can be in the same file as the
    /// certificates.
    pub fn read(certificates: &[u8], key: &[u8]) -> std::result::Result<Self, IdentityError> {
        Self::open(certificates, key, &mut || None)
    }
    /// Read a key and its certificates from a PKCS #12 file (RFC 7292). The
    /// certificate of the key comes first in the chain, and its issuers follow,
    /// each after the one that it signed (RFC 5246 section 7.4.2).
    pub fn package(raw: &[u8], password: &[u8]) -> std::result::Result<Self, Shut> {
        let found = pkcs12::read(raw, password)?;
        let key = found.keys.first().and_then(|raw| Private::der(raw));
        let key = key.ok_or(Shut::Missing)?;
        let mut chain = found.certificates;
        let fits = |raw: &Vec<u8>| leaf_key(raw).is_some_and(|own| key.fits(own));
        let own = chain.iter().position(fits).ok_or(Shut::Missing)?;
        chain[..=own].rotate_right(1);
        cert::line_up(&mut chain);
        chain.truncate(12);
        Ok(Self { chain, key })
    }
    /// As `read`, and get the password from `ask` if the key has one.
    pub fn open(
        certificates: &[u8],
        key: &[u8],
        ask: Ask,
    ) -> std::result::Result<Self, IdentityError> {
        let chain: Vec<_> = if certificates.first() == Some(&48) {
            vec![certificates.to_vec()]
        } else {
            blocks(certificates)
                .into_iter()
                .filter(|(label, _)| *label == b"CERTIFICATE")
                .filter_map(|(_, raw)| raw)
                .collect()
        };
        let size: usize = chain.iter().map(Vec::len).sum();
        let own = chain.first().and_then(|raw| leaf_key(raw));
        let own = own.filter(|_| chain.len() <= 12 && size <= 1 << 18);
        let own = own.ok_or(IdentityError::Certificate)?;
        let key = Private::read(key, ask)?;
        if !key.fits(own) {
            return Err(IdentityError::Mismatch);
        }
        Ok(Self { chain, key })
    }

    /// Whether its key is shorter than what most servers count.
    pub fn weak(&self) -> bool {
        let own = self.chain.first().and_then(|raw| leaf_key(raw));
        own.is_none_or(|own| own.weak())
    }

    /// What a scheme means for this key, or None if the two do not go together.
    fn algorithm(&self, scheme: u16, modern: bool) -> Option<Algorithm> {
        let own = leaf_key(self.chain.first()?)?;
        let algorithm = fitting(scheme, &own, modern)?;
        let fits = match (&self.key, algorithm, own) {
            (_, Algorithm::Pss(bits), Key::Pss(_, _, Some(only))) if bits != only => false,
            (Private::Rsa(key), Algorithm::Pss(bits), _) => roomy(key.bits(), bits),
            _ => true,
        };
        fits.then_some(algorithm)
    }
    /// The first scheme on the server's list that this key can use.
    pub(super) fn scheme(&self, offered: &[u8], modern: bool) -> Option<u16> {
        offered
            .chunks_exact(2)
            .map(|s| u16::from_be_bytes([s[0], s[1]]))
            .find(|scheme| self.algorithm(*scheme, modern).is_some())
    }

    /// Read what a client encrypted with this RSA key (RFC 8017 section 7.2.2). A
    /// real server must not tell whether that went well (RFC 5246 section 7.4.7.1).
    #[cfg(any(test, feature = "fixture"))]
    pub(super) fn opened(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let Private::Rsa(key) = &self.key else {
            return None;
        };
        let text = key.sign(sealed);
        let text = text.strip_prefix(&[0, 2])?;
        let end = text.iter().position(|b| *b == 0).filter(|end| *end >= 8)?;
        Some(text[end + 1..].to_vec())
    }

    /// Sign with a scheme that `scheme` chose.
    pub(super) fn sign(&self, scheme: u16, message: &[u8]) -> io::Result<Vec<u8>> {
        // TLS 1.2 has each of them.
        let algorithm = [false, true]
            .iter()
            .find_map(|modern| self.algorithm(scheme, *modern));
        let bad = || invalid("no signature");
        Ok(match (&self.key, algorithm.ok_or_else(bad)?) {
            (Private::Curve(_, key), Algorithm::Ec(bits)) => {
                let mac = |key: &[u8], text: &[u8]| hmac(bits, key, text);
                let pair = key.sign(&hash(bits, message), &mac);
                let (r, s) = pair.ok_or_else(bad)?;
                let body = [integer(&r), integer(&s)].concat();
                return Ok(tlv(48, &body));
            }
            (Private::Edwards(name, seed), _) => return Ok(name.sign(seed, message)),
            (Private::Rsa(key), Algorithm::Pss(bits)) => {
                let mut salt = random::<64>()?.to_vec();
                salt.truncate(bits / 8);
                key.sign(&pss(bits, &hash(bits, message), &salt, key.bits()))
            }
            (Private::Rsa(key), Algorithm::Pkcs1(bits)) => {
                let size = key.bits().div_ceil(8);
                key.sign(&pkcs1(bits, &hash(bits, message), size))
            }
            _ => return Err(bad()),
        })
    }
}

/// A DER value of at most 255 bytes.
fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    if body.len() > 127 {
        out.push(129);
    }
    out.push(body.len() as u8);
    out.extend(body);
    out
}
fn integer(bytes: &[u8]) -> Vec<u8> {
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    let mut body = bytes[zeros.min(bytes.len() - 1)..].to_vec();
    if body[0] > 127 {
        body.insert(0, 0);
    }
    tlv(2, &body)
}
