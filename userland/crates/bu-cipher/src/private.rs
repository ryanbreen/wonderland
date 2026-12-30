//! Private keys, as files keep them (RFC 5208, RFC 5915, and RFC 8017 appendix
//! A.1.2), and what they sign.
use super::{
    der::{self, Der},
    ec, edwards, field, fresh, hash, hmac, locked,
    pem::{decode, texts},
    quantum, random, rsa,
    signature::{pkcs1, pss, Algorithm, Key},
    x25519::x25519_basepoint,
    x448,
};
use std::io;

pub enum Private {
    Curve(ec::Name, Box<dyn ec::Scalar>),
    /// A curve of RFC 8032, and the seed.
    Edwards(edwards::Name, Vec<u8>),
    /// A key of X25519 (RFC 7748), which signs nothing.
    Exchange([u8; 32]),
    /// The same for X448.
    Longer([u8; 56]),
    Rsa(rsa::Private),
    /// A key for DSA or Diffie-Hellman.
    Field(field::Own),
    /// A key against quantum computers.
    Quantum(quantum::Own),
}
impl Drop for Private {
    /// The others do it by themselves.
    fn drop(&mut self) {
        match self {
            Self::Edwards(_, seed) => bu_sys::wipe(seed),
            Self::Exchange(own) => bu_sys::wipe(own),
            Self::Longer(own) => bu_sys::wipe(own),
            _ => {}
        }
    }
}

/// The object identifiers of a key on a curve and of one for RSA (RFC 3279 section 2.3).
pub const EC: &[u8] = b"\x2a\x86\x48\xce\x3d\x02\x01";
pub const RSA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01";
/// That of a key of X25519 (RFC 8410 section 3).
pub const X25519: &[u8] = b"\x2b\x65\x6e";
pub const X448: &[u8] = b"\x2b\x65\x6f";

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
            oid if field::Kind::of(oid).is_some() => {
                let group = field::Group::read(field::Kind::of(oid)?, algorithm.0)?;
                let mut key = Der(key);
                let own = field::Own::of(group, key.integer()?)?;
                key.end()?;
                Some(Self::Field(own))
            }
            oid if quantum::Set::of(oid).is_some() => {
                Some(Self::Quantum(quantum::Own::read(quantum::Set::of(oid)?, key)?))
            }
            oid => {
                // RFC 8410 section 7.
                let mut key = Der(key);
                let seed = key.read(4)?;
                key.end()?;
                if oid == X25519 {
                    return Some(Self::Exchange(seed.try_into().ok()?));
                }
                if oid == X448 {
                    return Some(Self::Longer(seed.try_into().ok()?));
                }
                let name = edwards::Name::of(oid)?;
                (seed.len() == name.size()).then(|| Self::Edwards(name, seed.to_vec()))
            }
        }
    }
    pub fn der(raw: &[u8]) -> Option<Self> {
        Self::pkcs8(raw)
            .or_else(|| Self::sec1(raw, None))
            .or_else(|| Self::pkcs1(raw))
            .or_else(|| field::older(raw).map(Self::Field))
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
            let raw = match raw {
                Some(raw) => locked::Opener::new(&password).key(&raw).ok(),
                None => locked::older(body, &password).ok(),
            };
            bu_sys::wipe(&mut password);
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
            Self::Field(key) if key.group.kind == field::Kind::Dsa => {
                Some(("DSA PRIVATE KEY", key.older()))
            }
            Self::Edwards(..)
            | Self::Exchange(_)
            | Self::Longer(_)
            | Self::Field(_)
            | Self::Quantum(_) => None,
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
            Self::Exchange(own) => fresh::info(&[&der::value(6, X25519)], der::value(4, own)),
            Self::Longer(own) => fresh::info(&[&der::value(6, X448)], der::value(4, own)),
            Self::Field(own) => {
                let [oid, group] = own.group.identifier();
                fresh::info(&[&oid, &group], der::integer(own.secret()))
            }
            Self::Quantum(own) => fresh::info(&[&der::value(6, own.set().oid())], own.der()),
        })
    }
    /// The public key as SubjectPublicKeyInfo (RFC 5280 section 4.1).
    pub fn public(&self) -> Vec<u8> {
        let (oid, more, key) = match self {
            Self::Curve(name, key) => (EC, der::value(6, name.oid()), key.public()),
            Self::Edwards(name, seed) => (name.oid(), Vec::new(), name.public(seed)),
            Self::Exchange(own) => (X25519, Vec::new(), x25519_basepoint(own).to_vec()),
            Self::Longer(own) => (X448, Vec::new(), x448::base(own).to_vec()),
            Self::Field(own) => {
                let group = &own.group;
                (group.kind.oid(), group.der(), der::integer(&own.public()))
            }
            Self::Quantum(own) => (own.set().oid(), Vec::new(), own.public().to_vec()),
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
            (Self::Field(own), Key::Dsa(other)) => {
                let group = &own.group;
                let numbers = [&group.p, &group.q, &group.g].map(|own| &own[..]);
                numbers == [other.p, other.q, other.g] && own.public() == other.y
            }
            (Self::Quantum(own), Key::Quantum(set, key)) => own.set() == set && own.public() == key,
            _ => false,
        }
    }
    /// The signature of a message. A curve of RFC 5480 gives it in DER. None if the
    /// algorithm is not one for this key.
    pub fn sign(&self, algorithm: Algorithm, message: &[u8]) -> io::Result<Option<Vec<u8>>> {
        match (self, algorithm) {
            (Self::Edwards(name, seed), _) => {
                let signature = name.sign(seed, message);
                super::clear_stack();
                Ok(Some(signature))
            }
            (Self::Quantum(own), _) => own.sign(message, &quantum::How::default()),
            (
                _,
                Algorithm::Ec(bits)
                | Algorithm::Pss(bits)
                | Algorithm::Pkcs1(bits)
                | Algorithm::Dsa(bits),
            ) => self.sign_digest(algorithm, &hash(bits, message), None),
            _ => Ok(None),
        }
    }
    /// The signature of the digest of a message, for each algorithm that has one. RSASSA-PSS takes
    /// a salt of so many bytes, or of as many as the digest has.
    pub fn sign_digest(
        &self,
        algorithm: Algorithm,
        digest: &[u8],
        salt: Option<usize>,
    ) -> io::Result<Option<Vec<u8>>> {
        let signature = self.signature(algorithm, digest, salt);
        super::clear_stack();
        signature
    }
    #[inline(never)]
    fn signature(
        &self,
        algorithm: Algorithm,
        digest: &[u8],
        salt: Option<usize>,
    ) -> io::Result<Option<Vec<u8>>> {
        Ok(match (self, algorithm) {
            (Self::Curve(_, key), Algorithm::Ec(bits)) => {
                let pair = key.sign(digest, &|key: &[u8], text: &[u8]| hmac(bits, key, text));
                pair.map(|(r, s)| der::sequence(&[&der::integer(&r), &der::integer(&s)]))
            }
            (Self::Rsa(key), Algorithm::Pss(bits)) => {
                let salt = salt.unwrap_or(bits / 8);
                let room = (key.bits() - 1).div_ceil(8);
                if room < bits / 8 + salt + 2 {
                    return Ok(None);
                }
                let mut own = Vec::new();
                while own.len() < salt {
                    own.extend(random::<64>()?);
                }
                Some(key.sign(&pss(bits, digest, &own[..salt], key.bits())))
            }
            (Self::Rsa(key), Algorithm::Pkcs1(bits)) => {
                let size = key.bits().div_ceil(8);
                Some(key.sign(&pkcs1(bits, digest, size)))
            }
            (Self::Field(key), Algorithm::Dsa(_)) if key.group.kind == field::Kind::Dsa => {
                let pair = key.sign(digest)?;
                pair.map(|[r, s]| der::sequence(&[&der::integer(&r), &der::integer(&s)]))
            }
            _ => None,
        })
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

/// The first key of RFC 7748 section 6.1 in the form of RFC 8410: it is read, it is written the same
/// way, and its public key is that of the vector.
#[test]
fn key_that_signs_nothing() {
    let secret = super::bytes("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    let head = super::bytes("302e020100300506032b656e04220420");
    let raw = [head, secret].concat();
    let own = Private::der(&raw).unwrap();
    assert_eq!(own.info(), Some(raw));
    assert!(own.older().is_none());
    assert_eq!(own.sign(Algorithm::Pkcs1(256), b"text").unwrap(), None);
    let public = own.public();
    let point = "302a300506032b656e0321008520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a";
    assert_eq!(public, super::bytes(point));
}
/// Salts of any size, which only a check for any or for that size takes.
#[test]
fn salts_of_other_sizes() {
    use super::signature::Salt;
    let own = Private::der(&fresh::Rsa::new(1024).unwrap().der()).unwrap();
    let Private::Rsa(key) = &own else {
        unreachable!()
    };
    let (n, e) = key.public();
    let (digest, e) = (hash(256, b"text"), e.to_be_bytes());
    let public = Key::Rsa(n, &e[1..]);
    let how = Algorithm::Pss(256);
    for salt in [0, 20, 94] {
        let signature = own.sign_digest(how, &digest, Some(salt)).unwrap().unwrap();
        let made = |salt| public.made_digest(how, &digest, &signature, salt);
        assert!(made(Salt::Any) && made(Salt::Of(salt)) && !made(Salt::Of(32)));
        assert!(!public.made(how, b"text", &signature));
    }
    assert_eq!(own.sign_digest(how, &digest, Some(95)).unwrap(), None);
}
