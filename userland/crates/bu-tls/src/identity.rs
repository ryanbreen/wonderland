//! A client's certificate and private key (RFC 5280, RFC 5958, RFC 5915, and
//! RFC 8017 appendix A.1.2), and the signature that proves they belong
//! together.
use super::cert::{blocks, decode, leaf_key, pkcs1, pss, texts, Der, Key};
use super::*;

/// What a client answers with when a server asks for its certificate.
pub struct Identity {
    /// The client's own certificate first, then those that lead to its issuer.
    pub(super) chain: Vec<Vec<u8>>,
    key: Private,
}
enum Private {
    P256(ec::P256Secret),
    P384(ec::P384Secret),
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

const P256: &[u8] = b"\x2a\x86\x48\xce\x3d\x03\x01\x07";
const P384: &[u8] = b"\x2b\x81\x04\x00\x22";

impl Private {
    fn curve(oid: &[u8], scalar: &[u8]) -> Option<Self> {
        match oid {
            P256 => ec::P256Secret::p256_key(scalar).map(Self::P256),
            P384 => ec::P384Secret::p384_key(scalar).map(Self::P384),
            _ => None,
        }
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
            b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01" => Self::pkcs1(key),
            _ => None,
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
            (Self::P256(own), Key::Ec(point)) => own.public() == point,
            (Self::P384(own), Key::Ec(point)) => own.public() == point,
            (Self::Rsa(own), Key::Rsa(n, e)) => own.public() == (n, e),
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
    /// certificate of the key comes first in the chain.
    pub fn package(raw: &[u8], password: &[u8]) -> std::result::Result<Self, Shut> {
        let found = pkcs12::read(raw, password)?;
        let key = found.keys.first().and_then(|raw| Private::der(raw));
        let key = key.ok_or(Shut::Missing)?;
        let mut chain = found.certificates;
        let fits = |raw: &Vec<u8>| leaf_key(raw).is_some_and(|own| key.fits(own));
        let own = chain.iter().position(fits).ok_or(Shut::Missing)?;
        chain[..=own].rotate_right(1);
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

    /// The first scheme on the server's list that this key can use. TLS 1.3
    /// ties each curve to one hash and has no older RSA signatures.
    pub(super) fn scheme(&self, offered: &[u8], modern: bool) -> Option<u16> {
        let usable = |scheme: &u16| match (&self.key, scheme) {
            (Private::P256(_), 0x403) | (Private::P384(_), 0x503) => true,
            (Private::P256(_), 0x503) | (Private::P384(_), 0x403) => !modern,
            (Private::Rsa(_), 0x804..=0x806) => true,
            (Private::Rsa(_), 0x401 | 0x501 | 0x601) => !modern,
            _ => false,
        };
        offered
            .chunks_exact(2)
            .map(|s| u16::from_be_bytes([s[0], s[1]]))
            .find(usable)
    }

    /// Sign with a scheme that `scheme` chose.
    pub(super) fn sign(&self, scheme: u16, message: &[u8]) -> io::Result<Vec<u8>> {
        let bits = match scheme {
            0x403 | 0x401 | 0x804 => 256,
            0x503 | 0x501 | 0x805 => 384,
            _ => 512,
        };
        let digest = hash(bits, message);
        let mac = |key: &[u8], text: &[u8]| hmac(bits, key, text);
        let pair = match &self.key {
            Private::P256(key) => key.sign(&digest, mac),
            Private::P384(key) => key.sign(&digest, mac),
            Private::Rsa(key) => {
                let encoded = if scheme >= 0x800 {
                    let mut salt = random::<64>()?.to_vec();
                    salt.truncate(bits / 8);
                    pss(bits, &digest, &salt, key.size())
                } else {
                    pkcs1(bits, &digest, key.size())
                };
                return Ok(key.sign(&encoded));
            }
        };
        let (r, s) = pair.ok_or_else(|| invalid("no signature"))?;
        let body = [integer(&r), integer(&s)].concat();
        Ok(tlv(48, &body))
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
