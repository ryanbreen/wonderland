//! New private keys, in the forms that files keep them in.
use super::{
    der::{integer, sequence, value},
    ec,
    private::{EC, RSA},
    random,
};
use bu_num::Natural;
use std::io;

/// PrivateKeyInfo (RFC 5208 section 5).
fn info(algorithm: &[&[u8]], key: &[u8]) -> Vec<u8> {
    sequence(&[&integer(&[0]), &sequence(algorithm), &value(4, key)])
}

/// A new key on a curve: the bytes of a PrivateKeyInfo.
pub fn curve(name: ec::Name) -> io::Result<Vec<u8>> {
    let size = name.size();
    // P-521 is the one curve whose order has fewer bits than its bytes.
    let top = if size == 66 { 1 } else { 255 };
    // The candidates of FIPS 186-5 appendix A.2.2: nearly each one is below the order.
    let (scalar, key) = loop {
        let mut scalar = random::<66>()?[..size].to_vec();
        scalar[0] &= top;
        if let Some(key) = name.key(&scalar) {
            break (scalar, key);
        }
    };
    // RFC 5915 section 3, with the public key that other programs look for.
    let point = value(0xa1, &value(3, &[&[0], &key.public()[..]].concat()));
    let own = sequence(&[&integer(&[1]), &value(4, &scalar), &point]);
    Ok(info(&[&value(6, EC), &value(6, name.oid())], &own))
}

/// The numbers of an RSA key (RFC 8017 section 3.2), as big-endian bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rsa {
    pub n: Vec<u8>,
    pub e: Vec<u8>,
    pub d: Vec<u8>,
    pub p: Vec<u8>,
    pub q: Vec<u8>,
    pub dp: Vec<u8>,
    pub dq: Vec<u8>,
    pub qi: Vec<u8>,
}

const EXPONENT: u64 = 65537;

fn number(bytes: &[u8]) -> Natural {
    let limbs = bytes.rchunks(8);
    let limbs = limbs.map(|part| part.iter().fold(0, |n, b| n << 8 | u64::from(*b)));
    Natural::new(limbs.collect())
}
fn bytes(n: &Natural) -> Vec<u8> {
    let limbs = n.limbs().iter().rev();
    let all: Vec<u8> = limbs.flat_map(|limb| limb.to_be_bytes()).collect();
    let zeros = all.iter().take_while(|b| **b == 0).count();
    all[zeros..].to_vec()
}
/// The inverse of `a` modulo `n`, which have no common factor (Knuth, TAOCP volume 2,
/// section 4.5.2, Algorithm X, without negative numbers).
fn inverse(a: &Natural, n: &Natural) -> Natural {
    let (mut old, mut rest) = (n.clone(), a.div_rem(n).1);
    let (mut before, mut now) = (Natural::from(0u64), Natural::from(1u64));
    while !rest.is_zero() {
        let (times, next) = old.div_rem(&rest);
        let step = times.mul(&now).div_rem(n).1;
        let sum = before.add(&n.sub(&step)).div_rem(n).1;
        (old, rest) = (rest, next);
        (before, now) = (now, sum);
    }
    before
}
/// A prime of this many bits, whose two highest are set, so that the product of two has
/// twice as many bits.
fn prime(bits: usize) -> io::Result<Natural> {
    let one = Natural::from(1u64);
    loop {
        let mut raw = random::<512>()?[..bits.div_ceil(8)].to_vec();
        raw[0] &= 255 >> (raw.len() * 8 - bits);
        let highest = Natural::from(3u64).shl(bits - 2);
        let found = number(&raw).combine(&highest, |a, b| a | b);
        let found = found.combine(&one, |a, b| a | b);
        // The exponent is prime, so it has to have no part in what is one less.
        if found.sub(&one).div_small(EXPONENT).1 != 0 && found.is_prime() {
            return Ok(found);
        }
    }
}

impl Rsa {
    /// A new key of 1024 to 8192 bits, an even number of them. Its primes are random, and
    /// making them takes a time that depends on them.
    pub fn new(bits: usize) -> io::Result<Self> {
        if !(1024..=8192).contains(&bits) || bits % 2 != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let one = Natural::from(1u64);
        let (p, q) = loop {
            let (p, q) = (prime(bits / 2)?, prime(bits / 2)?);
            // Two primes near each other give the key away (FIPS 186-5 appendix A.1.3).
            let (high, low) = if p.limbs().iter().rev().gt(q.limbs().iter().rev()) {
                (p, q)
            } else {
                (q, p)
            };
            if high.sub(&low).bits() > bits / 2 - 100 {
                break (high, low);
            }
        };
        let (less_p, less_q) = (p.sub(&one), q.sub(&one));
        // The least common multiple of RFC 8017 section 3.2.
        let (mut a, mut b) = (less_p.clone(), less_q.clone());
        while !b.is_zero() {
            (a, b) = (b.clone(), a.div_rem(&b).1);
        }
        let common = less_p.div_rem(&a).0.mul(&less_q);
        let d = inverse(&Natural::from(EXPONENT), &common);
        Ok(Self {
            n: bytes(&p.mul(&q)),
            e: bytes(&Natural::from(EXPONENT)),
            dp: bytes(&d.div_rem(&less_p).1),
            dq: bytes(&d.div_rem(&less_q).1),
            qi: bytes(&inverse(&q, &p)),
            d: bytes(&d),
            p: bytes(&p),
            q: bytes(&q),
        })
    }
    /// RSAPrivateKey (RFC 8017 appendix A.1.2).
    pub fn der(&self) -> Vec<u8> {
        let parts = [
            &[0][..],
            &self.n,
            &self.e,
            &self.d,
            &self.p,
            &self.q,
            &self.dp,
            &self.dq,
            &self.qi,
        ];
        value(48, &parts.map(integer).concat())
    }
    /// The same inside a PrivateKeyInfo.
    pub fn info(&self) -> Vec<u8> {
        info(&[&value(6, RSA), &value(5, &[])], &self.der())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        der::Der,
        private::Private,
        signature::{Algorithm, Key},
    };

    /// A key signs with what its file says, and its public key takes the signature.
    fn signs(raw: &[u8], algorithm: Algorithm) {
        let own = Private::der(raw).unwrap();
        let signature = own.sign(algorithm, b"text").unwrap().unwrap();
        let public = own.public();
        let mut info = Der::sequence(&public).unwrap();
        let mut kind = info.seq().unwrap();
        let bits = info.aligned_bits().unwrap();
        let key = match (kind.oid().unwrap(), &own) {
            (EC, Private::Curve(name, _)) => {
                assert_eq!(kind.oid(), Some(name.oid()));
                Key::Ec(*name, bits)
            }
            _ => {
                let mut pair = Der::sequence(bits).unwrap();
                Key::Rsa(pair.integer().unwrap(), pair.long().unwrap())
            }
        };
        assert!(own.fits(key));
        assert!(key.made(algorithm, b"text", &signature));
    }

    #[test]
    fn keys_on_curves() {
        for (name, bits) in [
            (ec::Name::P256, 256),
            (ec::Name::P384, 384),
            (ec::Name::P521, 512),
        ] {
            signs(&curve(name).unwrap(), Algorithm::Ec(bits));
        }
    }

    #[test]
    fn rsa_keys() {
        for bits in [1024, 2048] {
            let made = Rsa::new(bits).unwrap();
            assert_eq!(number(&made.n).bits(), bits);
            // RFC 8017 section 3.2 tells what each number is to the others.
            let [p, q, qi] = [&made.p, &made.q, &made.qi].map(|part| number(part));
            assert_eq!(q.mul(&qi).div_rem(&p).1, Natural::from(1u64));
            for (prime, less) in [(&p, &made.dp), (&q, &made.dq)] {
                let less_one = prime.sub(&Natural::from(1u64));
                let product = number(less).mul_small(EXPONENT);
                assert_eq!(product.div_rem(&less_one).1, Natural::from(1u64));
            }
            signs(&made.der(), Algorithm::Pkcs1(256));
            signs(&made.info(), Algorithm::Pkcs1(256));
        }
        assert!(Rsa::new(512).is_err() && Rsa::new(16384).is_err());
    }

    #[test]
    fn small_primes() {
        let found: Vec<u64> = (0..50).filter(|n| Natural::from(*n).is_prime()).collect();
        assert_eq!(
            found,
            [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47]
        );
        // 2^127 - 1 is prime, and 2^128 + 1 has no small factor.
        let one = Natural::from(1u64);
        assert!(Natural::power_of_two(127).sub(&one).is_prime());
        assert!(!Natural::power_of_two(128).add(&one).is_prime());
    }
}
