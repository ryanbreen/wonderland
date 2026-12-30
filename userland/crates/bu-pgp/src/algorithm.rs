//! The numbers of public keys and signatures, and what the algorithms do with them (RFC 9580,
//! 9, 11.1, and 13; RFC 4880, 9.1 to 9.4; RFC 6637).
use crate::say::{Failure, Result};
use bu_cipher::{dsa, ec, edwards, signature};
use bu_hash::Digest;

/// A hash by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hash(pub u8);
/// The number of each hash, what it is called, its name in the library, and its bits.
const HASHES: [(u8, &str, &str, usize); 7] = [
    (1, "MD5", "md5", 128),
    (2, "SHA1", "sha1", 160),
    (3, "RIPEMD160", "ripemd160", 160),
    (8, "SHA256", "sha256", 256),
    (9, "SHA384", "sha384", 384),
    (10, "SHA512", "sha512", 512),
    (11, "SHA224", "sha224", 224),
];
impl Hash {
    pub const MD5: Self = Self(1);
    pub const SHA1: Self = Self(2);
    pub const SHA256: Self = Self(8);
    pub const SHA384: Self = Self(9);
    pub const SHA512: Self = Self(10);
    pub fn all() -> impl Iterator<Item = Self> {
        HASHES.iter().map(|own| Self(own.0))
    }
    fn row(self) -> Option<&'static (u8, &'static str, &'static str, usize)> {
        HASHES.iter().find(|own| own.0 == self.0)
    }
    /// One by its name, or as `H8`.
    pub fn named(text: &[u8]) -> Option<Self> {
        let own = |row: &&(u8, &str, &str, usize)| row.1.as_bytes().eq_ignore_ascii_case(text);
        if let Some(own) = HASHES.iter().find(own) {
            return Some(Self(own.0));
        }
        let number = text.strip_prefix(b"H").or(text.strip_prefix(b"h"))?;
        let number = std::str::from_utf8(number).ok()?.parse().ok()?;
        Self(number).row().map(|own| Self(own.0))
    }
    pub fn name(self) -> &'static str {
        self.row().map_or("?", |own| own.1)
    }
    /// The bytes of a digest.
    pub fn size(self) -> usize {
        self.row().map_or(0, |own| own.3 / 8)
    }
    pub fn start(self) -> Option<Box<dyn Digest>> {
        bu_hash::new(self.row()?.2, None)
    }
    /// The digest with a key of RFC 2104, whose blocks have 128 bytes for the long ones.
    pub fn keyed(self, key: &[u8], raw: &[u8]) -> Vec<u8> {
        let mut block = vec![0; if self.size() > 32 { 128 } else { 64 }];
        let short = match key.len() > block.len() {
            true => self.of(&[key]),
            false => key.to_vec(),
        };
        block[..short.len()].copy_from_slice(&short);
        let [inner, outer] = [0x36, 0x5c].map(|pad| {
            let own = block.iter().map(|b| b ^ pad).collect::<Vec<u8>>();
            bu_secret::Secret(own)
        });
        bu_sys::wipe(&mut block);
        self.of(&[&outer, &self.of(&[&inner, raw])])
    }
    pub fn of(self, parts: &[&[u8]]) -> Vec<u8> {
        let Some(mut own) = self.start() else {
            return Vec::new();
        };
        for part in parts {
            own.update(part);
        }
        own.finish()
    }
}

/// What public keys are made of, by the number of the algorithm.
pub const RSA: u8 = 1;
pub const RSA_ENCRYPTS: u8 = 2;
pub const RSA_SIGNS: u8 = 3;
pub const ELGAMAL: u8 = 16;
pub const DSA: u8 = 17;
pub const ECDH: u8 = 18;
pub const ECDSA: u8 = 19;
pub const ELGAMAL_OLD: u8 = 20;
pub const EDDSA: u8 = 22;

/// The name of an algorithm for a person.
pub fn name(algorithm: u8) -> &'static str {
    match algorithm {
        RSA | RSA_ENCRYPTS | RSA_SIGNS => "RSA",
        ELGAMAL | ELGAMAL_OLD => "ELG",
        DSA => "DSA",
        ECDH => "ECDH",
        ECDSA => "ECDSA",
        EDDSA => "EDDSA",
        _ => "?",
    }
}
/// How many numbers a public key has, and how many of them its signatures have.
pub fn counts(algorithm: u8) -> Option<(usize, usize)> {
    Some(match algorithm {
        RSA | RSA_SIGNS => (2, 1),
        RSA_ENCRYPTS => (2, 0),
        ELGAMAL | ELGAMAL_OLD => (3, 0),
        DSA => (4, 2),
        ECDH => (3, 0),
        ECDSA | EDDSA => (2, 2),
        _ => return None,
    })
}
/// What a key can be used for at all: S, C, E, and A as in the flags.
pub fn usage(algorithm: u8) -> u8 {
    match algorithm {
        RSA => crate::keyblock::ALL,
        RSA_SIGNS | DSA | ECDSA | EDDSA => {
            crate::keyblock::SIGNS | crate::keyblock::CERTIFIES | crate::keyblock::AUTHENTICATES
        }
        RSA_ENCRYPTS | ELGAMAL | ELGAMAL_OLD | ECDH => crate::keyblock::ENCRYPTS,
        _ => 0,
    }
}

/// A curve by its object identifier.
#[derive(Debug, PartialEq)]
pub struct Curve {
    oid: &'static [u8],
    pub name: &'static str,
    /// The identifier in the usual form.
    pub dotted: &'static str,
    pub bits: usize,
    kind: Kind,
}
#[derive(Debug, PartialEq)]
enum Kind {
    Named(ec::Name),
    Koblitz,
    Edwards(edwards::Name),
    /// For encryption alone.
    Montgomery,
}
use Kind::{Edwards, Koblitz, Montgomery, Named};
/// What a private number does on a curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Doing {
    Ecdsa(ec::Name),
    /// secp256k1, of which only the check of a signature is here.
    Koblitz,
    Edwards(edwards::Name),
    X25519,
    X448,
}
const fn curve(
    oid: &'static [u8],
    name: &'static str,
    dotted: &'static str,
    bits: usize,
    kind: Kind,
) -> Curve {
    Curve {
        oid,
        name,
        dotted,
        bits,
        kind,
    }
}
#[rustfmt::skip]
static CURVES: [Curve; 13] = [
    curve(b"\x2b\x06\x01\x04\x01\xda\x47\x0f\x01", "ed25519", "1.3.6.1.4.1.11591.15.1", 255, Edwards(edwards::Name::Ed25519)),
    curve(b"\x2b\x65\x70", "ed25519", "1.3.101.112", 255, Edwards(edwards::Name::Ed25519)),
    curve(b"\x2b\x65\x71", "ed448", "1.3.101.113", 448, Edwards(edwards::Name::Ed448)),
    curve(b"\x2b\x06\x01\x04\x01\x97\x55\x01\x05\x01", "cv25519", "1.3.6.1.4.1.3029.1.5.1", 255, Montgomery),
    curve(b"\x2b\x65\x6e", "cv25519", "1.3.101.110", 255, Montgomery),
    curve(b"\x2b\x65\x6f", "cv448", "1.3.101.111", 448, Montgomery),
    curve(b"\x2a\x86\x48\xce\x3d\x03\x01\x07", "nistp256", "1.2.840.10045.3.1.7", 256, Named(ec::Name::P256)),
    curve(b"\x2b\x81\x04\x00\x22", "nistp384", "1.3.132.0.34", 384, Named(ec::Name::P384)),
    curve(b"\x2b\x81\x04\x00\x23", "nistp521", "1.3.132.0.35", 521, Named(ec::Name::P521)),
    curve(b"\x2b\x24\x03\x03\x02\x08\x01\x01\x07", "brainpoolP256r1", "1.3.36.3.3.2.8.1.1.7", 256, Named(ec::Name::Brainpool256)),
    curve(b"\x2b\x24\x03\x03\x02\x08\x01\x01\x0b", "brainpoolP384r1", "1.3.36.3.3.2.8.1.1.11", 384, Named(ec::Name::Brainpool384)),
    curve(b"\x2b\x24\x03\x03\x02\x08\x01\x01\x0d", "brainpoolP512r1", "1.3.36.3.3.2.8.1.1.13", 512, Named(ec::Name::Brainpool512)),
    curve(b"\x2b\x81\x04\x00\x0a", "secp256k1", "1.3.132.0.10", 256, Koblitz),
];
impl Curve {
    pub fn of(oid: &[u8]) -> Option<&'static Self> {
        CURVES.iter().find(|own| own.oid == oid)
    }
    /// The one that a new key gets for a name, in any case of its letters.
    pub fn named(name: &str) -> Option<&'static Self> {
        CURVES.iter().find(|own| own.name.eq_ignore_ascii_case(name) || own.dotted == name)
    }
    pub fn oid(&self) -> &'static [u8] {
        self.oid
    }
    pub fn does(&self) -> Doing {
        match self.kind {
            Named(own) => Doing::Ecdsa(own),
            Koblitz => Doing::Koblitz,
            Edwards(own) => Doing::Edwards(own),
            Montgomery if self.bits == 255 => Doing::X25519,
            Montgomery => Doing::X448,
        }
    }
    /// The hash and the cipher for the key of a message (RFC 6637, 12.2.1).
    pub fn wraps(&self) -> (Hash, crate::cipher::Cipher) {
        use crate::cipher::Cipher;
        match self.bits {
            0..=256 => (Hash::SHA256, Cipher::AES),
            257..=384 => (Hash::SHA384, Cipher::AES192),
            _ => (Hash::SHA512, Cipher::AES256),
        }
    }
    pub fn names() -> impl Iterator<Item = &'static str> {
        let new = |at: &usize| CURVES[..*at].iter().all(|own| own.name != CURVES[*at].name);
        (0..CURVES.len()).filter(new).map(|at| CURVES[at].name)
    }
}
/// A number without the zeros in front.
pub fn plain(raw: &[u8]) -> &[u8] {
    &raw[raw.iter().take_while(|b| **b == 0).count()..]
}
/// A number in so many bytes. None if it is larger.
fn filled(raw: &[u8], size: usize) -> Option<Vec<u8>> {
    let own = plain(raw);
    let mut out = vec![0; size.checked_sub(own.len())?];
    out.extend(own);
    Some(out)
}
pub fn bits(raw: &[u8]) -> usize {
    let own = plain(raw);
    own.first()
        .map_or(0, |b| own.len() * 8 - b.leading_zeros() as usize)
}

/// Whether the numbers of a signature are those of a key for a digest. An error says that this
/// cannot be told, which is no better than a bad signature.
pub fn holds(
    algorithm: u8,
    key: &[Vec<u8>],
    hash: Hash,
    digest: &[u8],
    sig: &[Vec<u8>],
) -> Result<bool> {
    let unusable = || Err(Failure::general());
    let (Some((of_key, of_sig)), Some(_)) = (counts(algorithm), hash.row()) else {
        return unusable();
    };
    if key.len() != of_key || sig.len() != of_sig || of_sig == 0 {
        return unusable();
    }
    Ok(match algorithm {
        RSA | RSA_SIGNS => {
            let (n, e) = (plain(&key[0]), plain(&key[1]));
            if !signature::sound(n, e) {
                return unusable();
            }
            let Some(sig) = filled(&sig[0], n.len()) else {
                return Ok(false);
            };
            let key = signature::Key::Rsa(n, e);
            if hash.0 == 3 {
                let whole = encoded(hash, digest, n.len());
                return Ok(key.recovered(&sig).is_some_and(|own| own == whole));
            }
            let bits = 8 * hash.size();
            key.made_digest(
                signature::Algorithm::Pkcs1(bits),
                digest,
                &sig,
                signature::Salt::Any,
            )
        }
        DSA => {
            let [p, q, g, y] = [0, 1, 2, 3].map(|n| plain(&key[n]));
            let key = dsa::Key { p, q, g, y };
            if !key.sound() || digest.len() < q.len() {
                return unusable();
            }
            key.verify(digest, plain(&sig[0]), plain(&sig[1]))
        }
        _ => {
            let Some(curve) = Curve::of(&key[0]) else {
                return unusable();
            };
            let point = &key[1][..];
            match (algorithm, &curve.kind) {
                (ECDSA, Named(_) | Koblitz) if digest.len() * 8 < curve.bits.min(512) => {
                    return unusable()
                }
                (ECDSA, Named(own)) => own.verify(point, digest, plain(&sig[0]), plain(&sig[1])),
                (ECDSA, Koblitz) => {
                    let (r, s) = (plain(&sig[0]), plain(&sig[1]));
                    ec::SECP256K1.verify(point, digest, r, s).is_some()
                }
                (EDDSA, Edwards(own)) => {
                    let half = own.size();
                    let point = match point {
                        [0x40, rest @ ..] if rest.len() == half => rest,
                        own if own.len() == half => own,
                        _ => return unusable(),
                    };
                    let halves = [filled(&sig[0], half), filled(&sig[1], half)];
                    let [Some(r), Some(s)] = halves else {
                        return Ok(false);
                    };
                    own.verify(point, digest, &[r, s].concat())
                }
                _ => return unusable(),
            }
        }
    })
}

/// A digest as RSA signs it, in so many bytes, which have room for it.
pub fn encoded(hash: Hash, digest: &[u8], size: usize) -> Vec<u8> {
    // RIPEMD-160 has no place in the protocols that the library serves (RFC 9580, 5.2.2).
    const RIPEMD: &[u8] = b"\x30\x21\x30\x09\x06\x05\x2b\x24\x03\x02\x01\x05\x00\x04\x14";
    match hash.0 {
        3 => signature::filled(&[RIPEMD, digest].concat(), size),
        _ => signature::pkcs1(8 * hash.size(), digest, size),
    }
}

/// The number that a key has whatever packets it is in: SHA-1 over its public numbers.
pub fn keygrip(algorithm: u8, key: &[Vec<u8>]) -> Option<Vec<u8>> {
    let signed = |raw: &[u8]| {
        let own = plain(raw);
        let zero = own.first().is_none_or(|b| b & 0x80 != 0);
        [&[0][..usize::from(zero)], own].concat()
    };
    let list = |all: &[(&str, Vec<u8>)]| {
        let mut own = Hash::SHA1.start()?;
        for (name, raw) in all {
            own.update(format!("(1:{name}{}:", raw.len()).as_bytes());
            own.update(raw);
            own.update(b")");
        }
        Some(own.finish())
    };
    match algorithm {
        RSA | RSA_ENCRYPTS | RSA_SIGNS => Some(Hash::SHA1.of(&[&signed(key.first()?)])),
        DSA | ELGAMAL | ELGAMAL_OLD => {
            let names = if algorithm == DSA { "pqgy" } else { "pgy" };
            let all: Vec<_> = (0..names.len())
                .map(|n| Some((&names[n..n + 1], signed(key.get(n)?))))
                .collect::<Option<_>>()?;
            list(&all)
        }
        _ => {
            let (curve, point) = (Curve::of(key.first()?)?, key.get(1)?);
            let short = |raw: &[u8]| plain(raw).to_vec();
            let [p, a, b, g, n] = match &curve.kind {
                Named(own) => own.numbers(),
                Koblitz => ec::SECP256K1.numbers(),
                own => {
                    let table = match own {
                        Edwards(edwards::Name::Ed25519) => ED25519,
                        Edwards(edwards::Name::Ed448) => ED448,
                        _ if curve.bits == 255 => X25519,
                        _ => return None,
                    };
                    let point = point.strip_prefix(b"\x40").filter(|own| own.len() % 2 == 0);
                    let point = point.unwrap_or(key.get(1)?);
                    let mut all: Vec<_> = table
                        .iter()
                        .map(|(name, digits)| Some((*name, crate::say::unhex(digits)?)))
                        .collect::<Option<_>>()?;
                    all.push(("q", point.to_vec()));
                    return list(&all);
                }
            };
            list(&[
                ("p", short(&p)),
                ("a", short(&a)),
                ("b", short(&b)),
                ("g", g),
                ("n", short(&n)),
                ("q", point.clone()),
            ])
        }
    }
}
type Table = &'static [(&'static str, &'static [u8])];
// The parameters of the curves with a form of their own (RFC 7748, 4, and RFC 8032, 5).
#[rustfmt::skip]
const ED25519: Table = &[
    ("p", b"7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffed"),
    ("a", b"01"),
    ("b", b"2dfc9311d490018c7338bf8688861767ff8ff5b2bebe27548a14b235eca6874a"),
    ("g", b"04216936d3cd6e53fec0a4e231fdd6dc5c692cc7609525a7b2c9562d608f25d51a6666666666666666666666666666666666666666666666666666666666666658"),
    ("n", b"1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed"),
];
#[rustfmt::skip]
const X25519: Table = &[
    ("p", b"7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffed"),
    ("a", b"01db41"),
    ("b", b"01"),
    ("g", b"04000000000000000000000000000000000000000000000000000000000000000920ae19a1b8a086b4e01edd2c7748d14c923d4d7e6d7c61b229e9c5a27eced3d9"),
    ("n", b"1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed"),
];
#[rustfmt::skip]
const ED448: Table = &[
    ("p", b"fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffffffff"),
    ("a", b"01"),
    ("b", b"fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffff6756"),
    ("g", b"044f1970c66bed0ded221d15a622bf36da9e146570470f1767ea6de324a3d3a46412ae1af72ab66511433b80e18b00938e2626a82bc70cc05e693f46716eb6bc248876203756c9c7624bea73736ca3984087789c1e05a0c2d73ad3ff1ce67c39c4fdbd132c4ed7c8ad9808795bf230fa14"),
    ("n", b"3fffffffffffffffffffffffffffffffffffffffffffffffffffffff7cca23e9c44edb49aed63690216cc2728dc58f552378c292ab5844f3"),
];
