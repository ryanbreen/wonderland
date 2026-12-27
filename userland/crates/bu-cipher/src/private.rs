//! Private keys, as files keep them (RFC 5208, RFC 5915, and RFC 8017 appendix
//! A.1.2), and what they sign.
use super::{
    der::{self, Der},
    ec, edwards, fresh, hash, hmac, locked,
    pem::{decode, texts},
    random, rsa,
    signature::{pkcs1, pss, Algorithm, Key},
};
use std::io;

pub enum Private {
    Curve(ec::Name, Box<dyn ec::Scalar>),
    /// A curve of RFC 8032, and the seed.
    Edwards(edwards::Name, Vec<u8>),
    Rsa(rsa::Private),
}
impl Drop for Private {
    /// The other two do it by themselves.
    fn drop(&mut self) {
        if let Self::Edwards(_, seed) = self {
            bu_sys::wipe(seed);
        }
    }
}

/// The object identifiers of a key on a curve and of one for RSA (RFC 3279 section 2.3).
pub const EC: &[u8] = b"\x2a\x86\x48\xce\x3d\x02\x01";
pub const RSA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01";

/// Why a file gives no key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// It has none of a known form, or the password is wrong.
    Form,
    /// The key needs a password.
    Encrypted,
}

/// What gives the password of a key.
pub type Ask<'a> = &'a mut dyn FnMut() -> Option<Vec<u8>>;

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
        let mut own = rsa::Private::new(n, e, d)?;
        // The two between them follow from the others.
        if let [Some(p), Some(q), Some(_), Some(_), Some(inverse)] =
            std::array::from_fn(|_| seq.integer())
        {
            own = own.with(p, q, inverse);
        }
        Some(Self::Rsa(own))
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
            EC => Self::sec1(key, Some(algorithm.oid()?)),
            // The last byte tells a key for PSS alone from one for each use.
            RSA | b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0a" => Self::pkcs1(key),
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
    pub fn der(raw: &[u8]) -> Option<Self> {
        Self::pkcs8(raw)
            .or_else(|| Self::sec1(raw, None))
            .or_else(|| Self::pkcs1(raw))
    }
    /// The first key of a file. Only PEM tells that a key has a password.
    pub fn read(text: &[u8], ask: Ask) -> Result<Self, Unread> {
        if text.first() == Some(&48) {
            return Self::der(text).ok_or(Unread::Form);
        }
        let texts = texts(text).into_iter();
        let own = texts.filter(|(label, _)| label.ends_with(b"PRIVATE KEY"));
        let (label, body) = own.take(1).next().ok_or(Unread::Form)?;
        let raw = decode(body);
        // The older formats put fields about the cipher in the block.
        let older = body.windows(9).any(|part| part == b"DEK-Info:");
        let raw = if label == b"ENCRYPTED PRIVATE KEY" || older {
            let mut password = ask().ok_or(Unread::Encrypted)?;
            let mut wide = locked::wide(&password);
            let raw = match raw {
                Some(raw) => locked::key(&raw, &password, &wide).ok(),
                None => locked::older(body, &password).ok(),
            };
            [&mut password, &mut wide]
                .into_iter()
                .for_each(|own| bu_sys::wipe(own));
            raw
        } else {
            raw
        };
        let mut raw = raw.ok_or(Unread::Form)?;
        let key = Self::der(&raw).ok_or(Unread::Form);
        bu_sys::wipe(&mut raw);
        super::clear_stack();
        key
    }
    /// The key as RSAPrivateKey (RFC 8017 appendix A.1.2) or ECPrivateKey (RFC 5915 section 3),
    /// with the label that PEM has for it. None for a key that has no such form, or whose primes
    /// are unknown.
    pub fn older(&self) -> Option<(&'static str, Vec<u8>)> {
        match self {
            Self::Curve(name, key) => Some(("EC PRIVATE KEY", fresh::sec1(*name, &**key, true))),
            Self::Rsa(key) => Some(("RSA PRIVATE KEY", fresh::Rsa::of(key)?.der())),
            Self::Edwards(..) => None,
        }
    }
    /// The key as PrivateKeyInfo (RFC 5958 section 2).
    pub fn info(&self) -> Option<Vec<u8>> {
        Some(match self {
            Self::Curve(name, key) => fresh::curve_info(*name, &**key),
            Self::Rsa(key) => fresh::Rsa::of(key)?.info(),
            Self::Edwards(name, seed) => {
                fresh::info(&[&der::value(6, name.oid())], der::value(4, seed))
            }
        })
    }
    /// The public key as SubjectPublicKeyInfo (RFC 5280 section 4.1).
    pub fn public(&self) -> Vec<u8> {
        let (oid, more, key) = match self {
            Self::Curve(name, key) => (EC, der::value(6, name.oid()), key.public()),
            Self::Edwards(name, seed) => (name.oid(), Vec::new(), name.public(seed)),
            Self::Rsa(key) => {
                let (n, e) = key.public();
                let e = der::integer(&e.to_be_bytes());
                (RSA, vec![5, 0], der::sequence(&[&der::integer(n), &e]))
            }
        };
        let algorithm = der::sequence(&[&der::value(6, oid), &more]);
        der::sequence(&[&algorithm, &der::value(3, &[&[0], &key[..]].concat())])
    }
    pub fn fits(&self, key: Key) -> bool {
        match (self, key) {
            (Self::Curve(name, own), Key::Ec(other, point)) => {
                *name == other && own.public() == point
            }
            (Self::Edwards(name, seed), Key::Edwards(other, point)) => {
                *name == other && name.public(seed) == point
            }
            (Self::Rsa(own), Key::Rsa(n, e) | Key::Pss(n, e, _)) => {
                let (own, less) = own.public();
                let less = less.to_be_bytes();
                own == n && less.iter().skip_while(|b| **b == 0).eq(e)
            }
            _ => false,
        }
    }
    /// The signature of a message. A curve of RFC 5480 gives it in DER. None if the
    /// algorithm is not one for this key.
    pub fn sign(&self, algorithm: Algorithm, message: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let signature = self.signature(algorithm, message);
        super::clear_stack();
        signature
    }
    #[inline(never)]
    fn signature(&self, algorithm: Algorithm, message: &[u8]) -> io::Result<Option<Vec<u8>>> {
        Ok(Some(match (self, algorithm) {
            (Self::Curve(..), Algorithm::Ec(bits)) => {
                let Some((r, s)) = self.pair(bits, message) else {
                    return Ok(None);
                };
                der::sequence(&[&der::integer(&r), &der::integer(&s)])
            }
            (Self::Edwards(name, seed), _) => name.sign(seed, message),
            (Self::Rsa(key), Algorithm::Pss(bits)) => {
                let mut salt = random::<64>()?.to_vec();
                salt.truncate(bits / 8);
                key.sign(&pss(bits, &hash(bits, message), &salt, key.bits()))
            }
            (Self::Rsa(key), Algorithm::Pkcs1(bits)) => {
                let size = key.bits().div_ceil(8);
                key.sign(&pkcs1(bits, &hash(bits, message), size))
            }
            _ => return Ok(None),
        }))
    }
    /// The two numbers of a signature with ECDSA (RFC 6979).
    pub fn pair(&self, bits: usize, message: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
        let Self::Curve(_, key) = self else {
            return None;
        };
        let mac = |key: &[u8], text: &[u8]| hmac(bits, key, text);
        let pair = key.sign(&hash(bits, message), &mac);
        super::clear_stack();
        pair
    }
}
