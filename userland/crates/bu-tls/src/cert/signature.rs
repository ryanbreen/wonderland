//! Public-key verification only. All scalars, points, and exponents in this
//! module are public. The variable-time arithmetic must never handle secrets.
use super::der::Der;
use crate::{ct_eq, dh, ec, edwards};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Algorithm {
    /// Each with the bits of its hash.
    Ec(usize),
    Pss(usize),
    Pkcs1(usize),
    Edwards(edwards::Name),
}

#[derive(Clone, Copy)]
pub(crate) enum Key<'a> {
    Ec(ec::Name, &'a [u8]),
    Rsa(&'a [u8], u32),
    /// An RSA key for PSS alone, and the one hash that it is for, if it says so
    /// (RFC 4055 section 3.1).
    Pss(&'a [u8], u32, Option<usize>),
    Edwards(edwards::Name, &'a [u8]),
}

fn hash(bits: usize, parts: &[&[u8]]) -> Vec<u8> {
    let mut h = bu_hash::new("sha2", Some(bits)).unwrap();
    for part in parts {
        h.update(part);
    }
    h.finish()
}

impl Key<'_> {
    /// Whether it is shorter than what counts for an authority or a server.
    pub(crate) fn weak(&self) -> bool {
        match self {
            Self::Rsa(n, _) | Self::Pss(n, ..) => bits(n) < 2048,
            _ => false,
        }
    }
    /// Whether this key made the signature and may vouch for something.
    pub(crate) fn verifies(&self, algorithm: Algorithm, message: &[u8], signature: &[u8]) -> bool {
        !self.weak() && self.made(algorithm, message, signature)
    }
    /// Whether this key made the signature, even if it is weak.
    pub(crate) fn made(&self, algorithm: Algorithm, message: &[u8], signature: &[u8]) -> bool {
        match (self, algorithm) {
            (Self::Ec(curve, key), Algorithm::Ec(bits)) => {
                let Some((r, s)) = ecdsa_signature(signature) else {
                    return false;
                };
                curve.verify(key, &hash(bits, &[message]), r, s)
            }
            (Self::Pss(_, _, Some(only)), Algorithm::Pss(bits)) if *only != bits => false,
            (Self::Rsa(n, e) | Self::Pss(n, e, _), Algorithm::Pss(bits)) => {
                rsa(n, *e, message, signature, bits, true)
            }
            (Self::Rsa(n, e), Algorithm::Pkcs1(bits)) => {
                rsa(n, *e, message, signature, bits, false)
            }
            (Self::Edwards(curve, key), Algorithm::Edwards(other)) if *curve == other => {
                curve.verify(key, message, signature)
            }
            _ => false,
        }
    }
}
/// The bits of a modulus without zeros in front.
fn bits(n: &[u8]) -> usize {
    8 * n.len() - n.first().map_or(0, |first| first.leading_zeros() as usize)
}

// RFC 8017 §§5.2.2 and 8. Bound both the public exponent and modulus.
fn rsa(n: &[u8], e: u32, message: &[u8], sig: &[u8], bits: usize, pss: bool) -> bool {
    if !(128..=1024).contains(&n.len())
        || sig.len() != n.len()
        || sig >= n
        || n[n.len() - 1] & 1 == 0
        || e < 3
        || e & 1 == 0
    {
        return false;
    }
    let nbits = self::bits(n);
    if nbits < 1024 || pss && !roomy(nbits, bits) {
        return false;
    }
    let em = dh::small_power(n, sig, e);
    let digest = hash(bits, &[message]);
    if pss {
        return verify_pss(&em, nbits - 1, bits, &digest);
    }
    ct_eq(&em, &pkcs1(bits, &digest, em.len()))
}

/// The entire DigestInfo and its padding (RFC 8017 §9.2), for a hash of SHA-2.
pub(crate) fn pkcs1(bits: usize, digest: &[u8], size: usize) -> Vec<u8> {
    let oid = match bits {
        224 => 4,
        256 => 1,
        384 => 2,
        _ => 3,
    };
    let len = digest.len() as u8;
    let mut want = vec![0xff; size - 20 - digest.len()];
    want[..2].copy_from_slice(&[0, 1]);
    want.extend([
        0,
        0x30,
        17 + len,
        0x30,
        13,
        6,
        9,
        0x60,
        0x86,
        0x48,
        1,
        0x65,
        3,
        4,
        2,
        oid,
        5,
        0,
        4,
        len,
    ]);
    want.extend(digest);
    want
}

/// Apply MGF1 (RFC 8017 section B.2.1) to a block.
fn mask(bits: usize, seed: &[u8], block: &mut [u8]) {
    for (i, part) in block.chunks_mut(bits / 8).enumerate() {
        let pad = hash(bits, &[seed, &(i as u32).to_be_bytes()]);
        for (byte, mask) in part.iter_mut().zip(pad) {
            *byte ^= mask;
        }
    }
}

/// Whether a modulus of this size has room for a signature of RSASSA-PSS.
pub(crate) fn roomy(modulus: usize, bits: usize) -> bool {
    (modulus - 1).div_ceil(8) >= 2 * (bits / 8) + 2
}
/// The encoding of RFC 8017 section 9.1.1 for a modulus of so many bits, with
/// a salt as long as the digest.
pub(crate) fn pss(bits: usize, digest: &[u8], salt: &[u8], modulus: usize) -> Vec<u8> {
    let size = (modulus - 1).div_ceil(8);
    let h = hash(bits, &[&[0; 8], digest, salt]);
    let mut em = vec![0; size - 2 - h.len() - salt.len()];
    em.push(1);
    em.extend(salt);
    mask(bits, &h, &mut em);
    em[0] &= 0xff >> (8 * size - (modulus - 1));
    em.extend(h);
    em.push(0xbc);
    em
}

// RFC 8017 §§9.1.2 and B.2.1, TLS's digest-sized salt and matching MGF1.
fn verify_pss(em: &[u8], em_bits: usize, bits: usize, digest: &[u8]) -> bool {
    let n = em_bits.div_ceil(8);
    let (prefix, em) = em.split_at(em.len() - n);
    let mask = 0xffu8 >> (8 * n - em_bits);
    if prefix.iter().any(|&x| x != 0) || em[n - 1] != 0xbc || em[0] & !mask != 0 {
        return false;
    }
    let (masked, h) = em[..n - 1].split_at(n - 1 - digest.len());
    let mut db = masked.to_vec();
    self::mask(bits, h, &mut db);
    db[0] &= mask;
    let sep = db.len() - digest.len() - 1;
    db[sep] == 1
        && db[..sep].iter().all(|&x| x == 0)
        && ct_eq(&hash(bits, &[&[0; 8], digest, &db[sep + 1..]]), h)
}

pub(crate) fn ecdsa_signature(sig: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut seq = Der::sequence(sig)?;
    let pair = (seq.integer()?, seq.integer()?);
    seq.end()?;
    Some(pair)
}
