//! Public-key verification only. All scalars, points, and exponents in this
//! module are public. The variable-time arithmetic must never handle secrets.
use super::der::Der;
use crate::{ct_eq, dh, dsa, ec, edwards, pss::Terms, quantum, sm2};

#[derive(Clone, Copy, PartialEq)]
pub enum Algorithm {
    /// Each with the bits of its hash.
    Ec(usize),
    Pss(Terms),
    Pkcs1(usize),
    Dsa(usize),
    Edwards(edwards::Name),
    Quantum(quantum::Set),
    /// SM2 with SM3. The digest has the signer's key as well as the message.
    Sm2,
}

#[derive(Clone, Copy)]
pub enum Key<'a> {
    Ec(ec::Name, &'a [u8]),
    /// The modulus and the exponent, as big-endian bytes without zeros in front.
    Rsa(&'a [u8], &'a [u8]),
    /// An RSA key for PSS alone, and what it may sign, if it says so (RFC 4055 section 3.1).
    Pss(&'a [u8], &'a [u8], Option<Terms>),
    Edwards(edwards::Name, &'a [u8]),
    Dsa(dsa::Key<'a>),
    /// One of the keys against quantum computers.
    Quantum(quantum::Set, &'a [u8]),
    /// A point of the curve of SM2.
    Sm2(&'a [u8]),
}

/// The salt that a signature of RSASSA-PSS has to have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Salt {
    /// So many bytes.
    Of(usize),
    /// So many or more.
    From(usize),
}
impl Salt {
    pub const ANY: Self = Self::From(0);
}

fn hash(bits: usize, parts: &[&[u8]]) -> Vec<u8> {
    crate::hash(bits, &parts.concat())
}

impl Algorithm {
    /// The bits of its hash. None for one that hashes by itself.
    pub fn bits(self) -> Option<usize> {
        match self {
            Self::Ec(bits) | Self::Pkcs1(bits) | Self::Dsa(bits) => Some(bits),
            Self::Pss(own) => Some(own.hash),
            Self::Edwards(_) | Self::Quantum(_) | Self::Sm2 => None,
        }
    }
}

impl Key<'_> {
    /// Whether it is shorter than what counts for an authority or a server.
    pub fn weak(&self) -> bool {
        match self {
            Self::Rsa(n, _) | Self::Pss(n, ..) => bits(n) < 2048,
            Self::Dsa(own) => bits(own.p) < 2048 || bits(own.q) < 224,
            _ => false,
        }
    }
    /// Whether this key made the signature and may vouch for something.
    pub fn verifies(&self, algorithm: Algorithm, message: &[u8], signature: &[u8]) -> bool {
        !self.weak() && self.made(algorithm, message, signature)
    }
    /// Whether this key made the signature, even if it is weak.
    pub fn made(&self, algorithm: Algorithm, message: &[u8], signature: &[u8]) -> bool {
        if let Some(bits) = algorithm.bits() {
            let salt = match algorithm {
                Algorithm::Pss(own) => Salt::Of(own.salt),
                _ => Salt::ANY,
            };
            return self.made_digest(algorithm, &hash(bits, &[message]), signature, salt);
        }
        match (self, algorithm) {
            (Self::Edwards(curve, key), Algorithm::Edwards(other)) if *curve == other => {
                curve.verify(key, message, signature)
            }
            (Self::Quantum(set, key), Algorithm::Quantum(other)) if *set == other => {
                quantum::verify(*set, key, message, signature, &quantum::How::default())
            }
            (Self::Sm2(key), Algorithm::Sm2) => sm2::digest(key, message)
                .is_some_and(|own| self.made_digest(algorithm, &own, signature, Salt::ANY)),
            _ => false,
        }
    }
    /// The same for the digest of a message, for each algorithm that has one. `salt` counts for
    /// RSASSA-PSS alone, in place of that of the algorithm.
    pub fn made_digest(
        &self,
        algorithm: Algorithm,
        digest: &[u8],
        signature: &[u8],
        salt: Salt,
    ) -> bool {
        match (self, algorithm) {
            (Self::Ec(curve, key), Algorithm::Ec(_)) => {
                let Some((r, s)) = ecdsa_signature(signature) else {
                    return false;
                };
                curve.verify(key, digest, r, s)
            }
            (Self::Sm2(key), Algorithm::Sm2) => ecdsa_signature(signature)
                .is_some_and(|(r, s)| ec::Name::Sm2.verify(key, digest, r, s)),
            (Self::Dsa(key), Algorithm::Dsa(_)) => {
                ecdsa_signature(signature).is_some_and(|(r, s)| key.verify(digest, r, s))
            }
            (Self::Pss(_, _, Some(only)), Algorithm::Pss(own)) if !only.allow(own) => false,
            (Self::Rsa(n, e) | Self::Pss(n, e, _), Algorithm::Pss(own)) => {
                rsa(n, e, digest, signature, own.hash, Some((own.mask, salt)))
            }
            (Self::Rsa(n, e), Algorithm::Pkcs1(bits)) => rsa(n, e, digest, signature, bits, None),
            _ => false,
        }
    }
}
impl Key<'_> {
    /// What an RSA key takes out of a signature, with its padding. None for another key, for one
    /// whose numbers cannot be, and for a signature of another size.
    pub fn recovered(&self, signature: &[u8]) -> Option<Vec<u8>> {
        match self {
            Self::Rsa(n, e) if sound(n, e) && signature.len() == n.len() && signature < n => {
                Some(dh::public_power(n, signature, e))
            }
            _ => None,
        }
    }
}
/// The bits of a modulus without zeros in front.
fn bits(n: &[u8]) -> usize {
    8 * n.len() - n.first().map_or(0, |first| first.leading_zeros() as usize)
}

/// Whether these can be the numbers of a public key: a modulus of 1024 to 16384 bits, and an odd
/// exponent from 3 up to that (RFC 8017 section 3.1). A long exponent makes each use of a long
/// modulus slow, so whoever sends the key gets no more than 64 bits for one of over 4096.
pub fn sound(n: &[u8], e: &[u8]) -> bool {
    let odd = |number: &[u8]| number.last().is_some_and(|b| b & 1 == 1);
    let above = e.len() < n.len() || e.len() == n.len() && e < n;
    let quick = e.len() <= 8 || n.len() <= 512;
    (128..=2048).contains(&n.len()) && odd(n) && odd(e) && e != [1] && above && quick
}
// RFC 8017 §§5.2.2 and 8. RSASSA-PSS has the hash of its mask and its salt besides.
fn rsa(
    n: &[u8],
    e: &[u8],
    digest: &[u8],
    sig: &[u8],
    bits: usize,
    pss: Option<(usize, Salt)>,
) -> bool {
    if !sound(n, e) || sig.len() != n.len() || sig >= n {
        return false;
    }
    let nbits = self::bits(n);
    if nbits < 1024 || pss.is_some() && (nbits - 1).div_ceil(8) < bits / 8 + 2 {
        return false;
    }
    let em = dh::public_power(n, sig, e);
    if let Some((mask, salt)) = pss {
        return verify_pss(&em, nbits - 1, (bits, mask), digest, salt);
    }
    ct_eq(&em, &pkcs1(bits, digest, em.len()))
}

/// The entire DigestInfo and its padding (RFC 8017 §9.2), for a hash of SHA-2, SHA-1, or MD5. The two
/// hashes of old TLS stand there without a DigestInfo (RFC 2246 section 4.7).
pub fn pkcs1(bits: usize, digest: &[u8], size: usize) -> Vec<u8> {
    let last = match bits {
        224 => 4,
        256 => 1,
        384 => 2,
        _ => 3,
    };
    let sha2 = [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, last];
    let name: &[u8] = match bits {
        128 => b"\x2a\x86\x48\x86\xf7\x0d\x02\x05",
        160 => &[0x2b, 0x0e, 3, 2, 0x1a],
        _ => &sha2,
    };
    let (named, len) = (name.len() as u8, digest.len() as u8);
    let mut info = Vec::new();
    if bits != crate::PAIR {
        info.extend([0x30, 8 + named + len, 0x30, 4 + named, 6, named]);
        info.extend(name);
        info.extend([5, 0, 4, len]);
    }
    info.extend(digest);
    filled(&info, size)
}
/// The padding of EMSA-PKCS1-v1_5 around what is signed, which leaves 11 bytes of the size.
pub fn filled(info: &[u8], size: usize) -> Vec<u8> {
    let mut want = vec![0xff; size - info.len()];
    want[..2].copy_from_slice(&[0, 1]);
    want[size - info.len() - 1] = 0;
    want.extend(info);
    want
}

/// Apply MGF1 (RFC 8017 section B.2.1) to a block.
pub(crate) fn mask(bits: usize, seed: &[u8], block: &mut [u8]) {
    for (i, part) in block.chunks_mut(bits / 8).enumerate() {
        let pad = hash(bits, &[seed, &(i as u32).to_be_bytes()]);
        for (byte, mask) in part.iter_mut().zip(pad) {
            *byte ^= mask;
        }
    }
}

/// The bytes of the longest salt that a modulus of this size has room for, beside a digest of so
/// many bits. None when there is not even room for that.
pub fn room(modulus: usize, bits: usize) -> Option<usize> {
    (modulus - 1).div_ceil(8).checked_sub(bits / 8 + 2)
}
/// The encoding of RFC 8017 section 9.1.1 for a modulus of so many bits, which has
/// room for the digest, the salt, and two bytes more.
pub fn pss(own: Terms, digest: &[u8], salt: &[u8], modulus: usize) -> Vec<u8> {
    let size = (modulus - 1).div_ceil(8);
    let h = hash(own.hash, &[&[0; 8], digest, salt]);
    let mut em = vec![0; size - 2 - h.len() - salt.len()];
    em.push(1);
    em.extend(salt);
    mask(own.mask, &h, &mut em);
    em[0] &= 0xff >> (8 * size - (modulus - 1));
    em.extend(h);
    em.push(0xbc);
    em
}

// RFC 8017 §§9.1.2 and B.2.1. The second of the hashes is that of MGF1.
fn verify_pss(
    em: &[u8],
    em_bits: usize,
    (bits, under): (usize, usize),
    digest: &[u8],
    salt: Salt,
) -> bool {
    let n = em_bits.div_ceil(8);
    let (prefix, em) = em.split_at(em.len() - n);
    let mask = 0xffu8 >> (8 * n - em_bits);
    if prefix.iter().any(|&x| x != 0) || em[n - 1] != 0xbc || em[0] & !mask != 0 {
        return false;
    }
    let (masked, h) = em[..n - 1].split_at(n - 1 - digest.len());
    let mut db = masked.to_vec();
    self::mask(under, h, &mut db);
    db[0] &= mask;
    let sep = match salt {
        Salt::Of(size) => match db.len().checked_sub(size + 1) {
            Some(sep) => sep,
            None => return false,
        },
        Salt::From(least) => match db.iter().position(|b| *b != 0) {
            Some(sep) if db.len() - sep > least => sep,
            _ => return false,
        },
    };
    db[sep] == 1
        && db[..sep].iter().all(|&x| x == 0)
        && ct_eq(&hash(bits, &[&[0; 8], digest, &db[sep + 1..]]), h)
}

pub fn ecdsa_signature(sig: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut seq = Der::sequence(sig)?;
    let pair = (seq.integer()?, seq.integer()?);
    seq.end()?;
    Some(pair)
}
