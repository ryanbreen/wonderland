//! Private keys, as files keep them (RFC 5208, RFC 5915, and RFC 8017 appendix
//! A.1.2), and what they sign.
use super::{
    der::{self, Der},
    ec, edwards, field, fresh, hash, hmac, locked,
    pem::{decode, texts},
    pss, quantum, random, rsa,
    signature::{self, pkcs1, Algorithm, Key},
    sm2,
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
    /// An RSA key for RSASSA-PSS alone, and what it may sign, if it says so.
    Pss(rsa::Private, Option<pss::Terms>),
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
    /// ECPrivateKey (RFC 5915 section 3). `oid` names the curve when the
    /// structure around it did.
    fn sec1(raw: &[u8], oid: Option<&[u8]>) -> Option<Self> {
        let mut seq = Der::sequence(raw)?;
        if seq.number()? != 1 {
            return None;
        }
        let scalar = seq.read(4)?;
        let own = match seq.peek() {
            Some(0xa0) => {
                let mut own = Der(seq.read(0xa0)?);
                let oid = own.oid()?;
                own.end()?;
                Some(oid)
            }
            _ => None,
        };
        if oid.is_some() && own.is_some() && oid != own {
            return None;
        }
        let name = ec::Name::of(own.or(oid)?)?;
        let key = name.key(scalar)?;
        if seq.peek().is_none() {
            return Some(Self::Curve(name, key));
        }
        let mut own = Der(seq.read(0xa1)?);
        let point = own.aligned_bits()?;
        own.end()?;
        seq.end()?;
        if !name.holds(point) {
            return None;
        }
        // The first coordinate and the last bit of the second one say it all.
        let public = key.public();
        let matched = point[1..=name.size()] == public[1..=name.size()]
            && match point[0] {
                4 => point.last() == public.last(),
                sign => public.last().is_some_and(|last| last & 1 == sign & 1),
            };
        let key = match matched {
            true => key,
            false => Box::new(ec::Unmatched(key)),
        };
        Some(Self::Curve(name, key))
    }
    /// RSAPrivateKey (RFC 8017 appendix A.1.2) with two primes.
    fn pkcs1(raw: &[u8]) -> Option<rsa::Private> {
        let mut seq = Der::sequence(raw)?;
        if seq.read(2)? != [0] {
            return None;
        }
        let n = seq.integer()?;
        let e = seq.number()?;
        let d = seq.integer()?;
        let mut own = rsa::Private::new(n, e, d)?;
        // The two between them follow from the others, so that they are only compared.
        let (p, q, dp, dq) = (
            seq.integer()?,
            seq.integer()?,
            seq.integer()?,
            seq.integer()?,
        );
        own = own.with(p, q, seq.integer()?);
        own.exponents = Some([dp.to_vec(), dq.to_vec()]);
        seq.end()?;
        Some(own)
    }
    /// PrivateKeyInfo (RFC 5208 section 5).
    fn pkcs8(raw: &[u8]) -> Option<Self> {
        let mut seq = Der::sequence(raw)?;
        if !matches!(seq.read(2)?, [0 | 1]) {
            return None;
        }
        let mut algorithm = seq.seq()?;
        let key = seq.read(4)?;
        // Attributes, and the public key once more.
        while let Some(tag @ (0xa0 | 0xa1 | 0x81)) = seq.peek() {
            seq.read(tag)?;
        }
        seq.end()?;
        match algorithm.oid()? {
            EC => {
                let oid = algorithm.oid()?;
                algorithm.end()?;
                Self::sec1(key, Some(oid))
            }
            RSA => Self::pkcs1(key).map(Self::Rsa),
            pss::OID => {
                let terms = match algorithm.peek() {
                    Some(_) => Some(pss::Terms::read(algorithm.seq()?)?),
                    None => None,
                };
                algorithm.end()?;
                Some(Self::Pss(Self::pkcs1(key)?, terms))
            }
            oid if field::Kind::of(oid).is_some() => {
                let group = field::Group::read(field::Kind::of(oid)?, algorithm.0)?;
                let mut key = Der(key);
                let own = field::Own::of(group, key.integer()?)?;
                key.end()?;
                Some(Self::Field(own))
            }
            oid if quantum::Set::of(oid).is_some() => Some(Self::Quantum(quantum::Own::read(
                quantum::Set::of(oid)?,
                key,
            )?)),
            oid => {
                // RFC 8410 section 7.
                algorithm.end()?;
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
            .or_else(|| Self::pkcs1(raw).map(Self::Rsa))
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
            Self::Curve(name, key) => {
                let label = match name {
                    ec::Name::Sm2 => "SM2 PRIVATE KEY",
                    _ => "EC PRIVATE KEY",
                };
                Some((label, fresh::sec1(*name, &**key, true)))
            }
            Self::Rsa(key) => Some(("RSA PRIVATE KEY", fresh::Rsa::of(key)?.der())),
            Self::Pss(key, _) => Some(("RSA-PSS PRIVATE KEY", fresh::Rsa::of(key)?.der())),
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
            Self::Pss(key, limits) => alone(&fresh::Rsa::of(key)?, *limits),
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
            Self::Rsa(key) => (RSA, vec![5, 0], numbers(key)),
            Self::Pss(key, terms) => {
                let terms = terms.map_or(Vec::new(), pss::Terms::der);
                (pss::OID, terms, numbers(key))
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
            (Self::Curve(ec::Name::Sm2, own), Key::Sm2(point)) => own.public() == point,
            (Self::Edwards(name, seed), Key::Edwards(other, point)) => {
                *name == other && name.public(seed) == point
            }
            (Self::Rsa(own), Key::Rsa(n, e)) | (Self::Pss(own, _), Key::Pss(n, e, _)) => {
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
            (Self::Curve(ec::Name::Sm2, key), Algorithm::Sm2) => {
                match sm2::digest(&key.public(), message) {
                    Some(digest) => self.sign_digest(algorithm, &digest),
                    None => Ok(None),
                }
            }
            _ => match algorithm.bits() {
                Some(bits) => self.sign_digest(algorithm, &hash(bits, message)),
                None => Ok(None),
            },
        }
    }
    /// The signature of the digest of a message, for each algorithm that has one.
    pub fn sign_digest(&self, algorithm: Algorithm, digest: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let signature = self.signature(algorithm, digest);
        super::clear_stack();
        signature
    }
    #[inline(never)]
    fn signature(&self, algorithm: Algorithm, digest: &[u8]) -> io::Result<Option<Vec<u8>>> {
        Ok(match (self, algorithm) {
            (Self::Curve(ec::Name::Sm2, key), Algorithm::Sm2) => sm2::sign(&**key, digest)?,
            (Self::Curve(name, key), Algorithm::Ec(bits)) if *name != ec::Name::Sm2 => {
                let pair = key.sign(digest, &|key: &[u8], text: &[u8]| hmac(bits, key, text));
                pair.map(|(r, s)| der::sequence(&[&der::integer(&r), &der::integer(&s)]))
            }
            (Self::Pss(_, Some(only)), Algorithm::Pss(own)) if !only.allow(own) => None,
            (Self::Rsa(key) | Self::Pss(key, _), Algorithm::Pss(own)) => {
                if signature::room(key.bits(), own.hash).is_none_or(|most| own.salt > most) {
                    return Ok(None);
                }
                let mut salt = Vec::new();
                while salt.len() < own.salt {
                    salt.extend(random::<64>()?);
                }
                let text = signature::pss(own, digest, &salt[..own.salt], key.bits());
                Some(key.sign(&text))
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

/// An RSA key as PrivateKeyInfo that is for RSASSA-PSS alone (RFC 4055 section 3.1).
pub fn alone(key: &fresh::Rsa, limits: Option<pss::Terms>) -> Vec<u8> {
    let limits = limits.map_or(Vec::new(), pss::Terms::der);
    fresh::info(&[&der::value(6, pss::OID), &limits], key.der())
}
/// The modulus and the exponent of a key as RSAPublicKey (RFC 8017 appendix A.1.1).
fn numbers(key: &rsa::Private) -> Vec<u8> {
    let (n, e) = key.public();
    der::sequence(&[&der::integer(n), &der::integer(&e.to_be_bytes())])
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
    let point =
        "302a300506032b656e0321008520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a";
    assert_eq!(public, super::bytes(point));
}
/// An elliptic key whose file has the point of another number is read, and a check tells it. A point
/// that is not on the curve, and anything behind it, is damage.
#[test]
fn points_of_other_keys() {
    let name = ec::Name::P256;
    let [own, other] = [1, 2].map(|n| name.key(&[n; 32]).unwrap().public());
    let file = |point: &[u8], more: &[u8]| {
        let (oid, point) = (der::value(6, name.oid()), [&[0], point].concat());
        let parts: [&[u8]; 5] = [
            &der::integer(&[1]),
            &der::value(4, &[1; 32]),
            &der::value(0xa0, &oid),
            &der::value(0xa1, &der::value(3, &point)),
            more,
        ];
        match Private::der(&der::sequence(&parts)) {
            Some(Private::Curve(_, ref key)) => Some(key.is_matched()),
            _ => None,
        }
    };
    assert_eq!(file(&own, b""), Some(true));
    assert_eq!(file(&other, b""), Some(false));
    let mut wrong = own.clone();
    wrong[64] ^= 1;
    assert_eq!(file(&wrong, b""), None);
    assert_eq!(file(&own, &[5, 0]), None);
}
/// An RSA key needs all of its numbers, and a check looks at each.
#[test]
fn numbers_of_rsa_keys() {
    let raw = fresh::Rsa::new(1024).unwrap().der();
    let mut all = Der::sequence(&raw).unwrap();
    let parts: Vec<Vec<u8>> = (0..9)
        .map(|_| der::integer(all.integer().unwrap()))
        .collect();
    let read = |parts: &[Vec<u8>]| {
        let parts: Vec<&[u8]> = parts.iter().map(|own| &own[..]).collect();
        match Private::der(&der::sequence(&parts)) {
            Some(Private::Rsa(ref own)) => Some(fresh::Rsa::is_sound_file(own)),
            _ => None,
        }
    };
    assert_eq!(read(&parts), Some(true));
    assert_eq!(read(&parts[..8]), None);
    for at in [3, 4, 5, 6, 7, 8] {
        let mut bad = parts.clone();
        *bad[at].last_mut().unwrap() ^= 2;
        assert_ne!(read(&bad), Some(true), "{at}");
    }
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
    let usual = pss::Terms::usual(256);
    let of = |salt| Algorithm::Pss(pss::Terms { salt, ..usual });
    for salt in [0, 20, 94] {
        let signature = own.sign_digest(of(salt), &digest).unwrap().unwrap();
        let made = |salt| public.made_digest(of(32), &digest, &signature, salt);
        assert!(
            made(Salt::From(salt))
                && !made(Salt::From(salt + 1))
                && made(Salt::Of(salt))
                && !made(Salt::Of(32))
        );
        assert!(public.made(of(salt), b"text", &signature));
        assert!(!public.made(of(32), b"text", &signature));
    }
    assert_eq!(own.sign_digest(of(95), &digest).unwrap(), None);
}
/// A key for RSASSA-PSS alone keeps its numbers, and signs and checks nothing else.
#[test]
fn keys_with_limits() {
    let raw = fresh::Rsa::new(1024).unwrap().der();
    let only = pss::Terms {
        mask: 160,
        salt: 40,
        ..pss::Terms::usual(256)
    };
    for terms in [None, Some(only)] {
        let info = Private::Pss(Private::pkcs1(&raw).unwrap(), terms)
            .info()
            .unwrap();
        let own = Private::der(&info).unwrap();
        assert!(matches!(&own, Private::Pss(_, found) if *found == terms));
        assert_eq!(own.info(), Some(info));
        let Private::Pss(key, _) = &own else {
            unreachable!()
        };
        let (n, e) = key.public();
        let e = e.to_be_bytes();
        let public = Key::Pss(n, &e[1..], terms);
        assert!(own.fits(public) && !own.fits(Key::Rsa(n, &e[1..])));
        let made = |how| own.sign(how, b"text").unwrap();
        assert!(made(Algorithm::Pkcs1(256)).is_none());
        let signature = made(Algorithm::Pss(only)).unwrap();
        assert!(public.made(Algorithm::Pss(only), b"text", &signature));
        for other in [
            pss::Terms { salt: 39, ..only },
            pss::Terms { mask: 256, ..only },
            pss::Terms { hash: 384, ..only },
        ] {
            let other = Algorithm::Pss(other);
            assert_eq!(made(other).is_some(), terms.is_none());
            let own = Key::Rsa(n, &e[1..]);
            if let Some(signature) = made(other) {
                assert!(own.made(other, b"text", &signature));
            }
        }
    }
}
