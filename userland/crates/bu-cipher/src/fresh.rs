//! New private keys, in the forms that files keep them in.
use super::{
    der::{integer, sequence, value},
    dh::public_power,
    ec,
    num::{Field, Num},
    private::{EC, RSA},
    random, rsa,
};
use bu_num::Natural;
use std::io;

/// A sequence of values with secrets in them, which it wipes.
fn secrets(mut parts: Vec<Vec<u8>>) -> Vec<u8> {
    let mut all = parts.concat();
    let out = value(48, &all);
    parts.iter_mut().for_each(|part| bu_sys::wipe(part));
    bu_sys::wipe(&mut all);
    out
}
/// PrivateKeyInfo (RFC 5208 section 5).
pub(crate) fn info(algorithm: &[&[u8]], mut key: Vec<u8>) -> Vec<u8> {
    let own = value(4, &key);
    bu_sys::wipe(&mut key);
    secrets(vec![integer(&[0]), sequence(algorithm), own])
}

/// A new key on a curve: the bytes of a PrivateKeyInfo.
pub fn curve(name: ec::Name) -> io::Result<Vec<u8>> {
    let size = name.size();
    // P-521 is the one curve whose order has fewer bits than its bytes.
    let top = if size == 66 { 1 } else { 255 };
    // The candidates of FIPS 186-5 appendix A.2.2: nearly each one is below the order.
    let (mut scalar, key) = loop {
        let mut scalar = random::<66>()?[..size].to_vec();
        scalar[0] &= top;
        if let Some(key) = name.key(&scalar) {
            break (scalar, key);
        }
    };
    let raw = curve_info(name, &*key);
    bu_sys::wipe(&mut scalar);
    Ok(raw)
}
/// ECPrivateKey (RFC 5915 section 3), with the public key that other programs look for, and the
/// name of the curve unless it stands around it.
pub(crate) fn sec1(name: ec::Name, key: &dyn ec::Scalar, named: bool) -> Vec<u8> {
    let own = match named {
        true => value(0xa0, &value(6, name.oid())),
        false => Vec::new(),
    };
    let point = value(0xa1, &value(3, &[&[0], &key.public()[..]].concat()));
    secrets(vec![integer(&[1]), value(4, &key.secret().0), own, point])
}
/// The same key as a PrivateKeyInfo.
pub(crate) fn curve_info(name: ec::Name, key: &dyn ec::Scalar) -> Vec<u8> {
    let own = sec1(name, key, false);
    info(&[&value(6, EC), &value(6, name.oid())], own)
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

pub(crate) fn number(bytes: &[u8]) -> Natural {
    let limbs = bytes.rchunks(8);
    let limbs = limbs.map(|part| part.iter().fold(0, |n, b| n << 8 | u64::from(*b)));
    Natural::new(limbs.collect())
}
pub(crate) fn bytes(n: &Natural) -> Vec<u8> {
    let limbs = n.limbs().iter().rev();
    let all: Vec<u8> = limbs.flat_map(|limb| limb.to_be_bytes()).collect();
    let zeros = all.iter().take_while(|b| **b == 0).count();
    all[zeros..].to_vec()
}
impl Drop for Rsa {
    fn drop(&mut self) {
        let parts = [&mut self.d, &mut self.p, &mut self.q];
        let more = [&mut self.dp, &mut self.dq, &mut self.qi];
        parts
            .into_iter()
            .chain(more)
            .for_each(|part| bu_sys::wipe(part));
    }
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
/// The odd primes below 2^13, as many together as have a product below 2^32.
pub(crate) fn small_primes() -> Vec<(u64, Vec<u64>)> {
    let mut groups = vec![(1, Vec::new())];
    let is_prime = |n: &u64| {
        (3..)
            .step_by(2)
            .take_while(|d| d * d <= *n)
            .all(|d| n % d != 0)
    };
    for prime in (3..1 << 13).step_by(2).filter(is_prime) {
        match groups.last_mut() {
            Some((product, group)) if *product * prime >> 32 == 0 => {
                *product *= prime;
                group.push(prime);
            }
            _ => groups.push((prime, vec![prime])),
        }
    }
    groups
}
/// Whether one of these primes divides a number.
pub(crate) fn has_factor(limbs: &[u64], groups: &[(u64, Vec<u64>)]) -> bool {
    groups.iter().any(|(product, group)| {
        let rest = limbs.iter().rev().fold(0, |rest, limb| {
            let high = (rest << 32 | limb >> 32) % product;
            (high << 32 | limb & 0xffff_ffff) % product
        });
        group.iter().any(|prime| rest % prime == 0)
    })
}
/// Whether an odd number above 41 passes the strong tests of Miller and Rabin to the first 13
/// primes. Nearly each number that is no prime fails the first one.
fn is_strong<const N: usize>(raw: &[u8]) -> bool {
    let n = Num::<N>::read(raw);
    let f = Field::new(n);
    let (one, last) = (f.one(), f.negative(f.one()));
    // Two to the half of what is one less than a prime is one or minus one (Euler's criterion),
    // which takes no products but squares.
    let power = halved(&f, n);
    if power != one && power != last {
        return false;
    }
    let less = n.sub(Num::ONE).0;
    let zeros = less.0.iter().take_while(|limb| **limb == 0).count();
    let twos = 64 * zeros + less.0[zeros].trailing_zeros() as usize;
    [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41]
        .iter()
        .all(|base| {
            let mut own = Num::ZERO;
            own.0[0] = *base;
            let mut power = f.secret_power(f.encode(own), less.bits().take(64 * N - twos));
            let mut left = twos;
            while power != last && left > 1 && power != one {
                power = f.square(power);
                left -= 1;
            }
            power == last || power == one && left == twos
        })
}
/// The same in the smallest numbers that have room for so many bits, up to 10240.
fn strong(bits: usize, raw: &[u8]) -> bool {
    match bits {
        ..=256 => is_strong::<4>(raw),
        ..=512 => is_strong::<8>(raw),
        ..=1024 => is_strong::<16>(raw),
        ..=1536 => is_strong::<24>(raw),
        ..=2048 => is_strong::<32>(raw),
        ..=3072 => is_strong::<48>(raw),
        ..=4096 => is_strong::<64>(raw),
        ..=6144 => is_strong::<96>(raw),
        ..=8192 => is_strong::<128>(raw),
        _ => is_strong::<160>(raw),
    }
}
/// Whether an odd number of up to 10240 bits is one that nearly each number fails to be that is
/// no prime. It takes one power.
pub(crate) fn likely(raw: &[u8]) -> bool {
    fn sized<const N: usize>(raw: &[u8]) -> bool {
        let n = Num::<N>::read(raw);
        let f = Field::new(n);
        let power = halved(&f, n);
        power == f.one() || power == f.negative(f.one())
    }
    match 8 * raw.len() {
        ..=512 => sized::<8>(raw),
        ..=1024 => sized::<16>(raw),
        ..=1536 => sized::<24>(raw),
        ..=2048 => sized::<32>(raw),
        ..=3072 => sized::<48>(raw),
        ..=4096 => sized::<64>(raw),
        ..=6144 => sized::<96>(raw),
        ..=8192 => sized::<128>(raw),
        _ => sized::<160>(raw),
    }
}
/// Two to the half of what is one less than a number, modulo it.
fn halved<const N: usize>(f: &Field<N>, n: Num<N>) -> Num<N> {
    let mut power = f.one();
    for bit in n.bits().take(64 * N - 1) {
        power = f.square(power);
        power = power.select(f.twice(power), bit);
    }
    power
}
/// A prime of this many bits, whose two highest are set, so that the product of two has
/// twice as many bits.
fn prime(bits: usize, exponent: u64) -> io::Result<Natural> {
    let one = Natural::from(1u64);
    let small = small_primes();
    loop {
        let mut raw = random::<512>()?[..bits.div_ceil(8)].to_vec();
        raw[0] &= 255 >> (raw.len() * 8 - bits);
        let highest = Natural::from(3u64).shl(bits - 2);
        let found = number(&raw).combine(&highest, |a, b| a | b);
        let found = found.combine(&one, |a, b| a | b);
        // The exponent has no factor in common with what is one less.
        let alone = |less: Natural| {
            let (mut a, mut b) = (exponent, less.div_small(exponent).1);
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a == 1
        };
        if !has_factor(found.limbs(), &small)
            && alone(found.sub(&one))
            && strong(bits, &bytes(&found))
            && found.passes_lucas()
        {
            return Ok(found);
        }
    }
}

/// Whether a number of up to 10240 bits is a prime. Up to 64 bits the answer is sure, and above
/// that no number is known that gets the wrong one.
pub fn is_prime(raw: &[u8]) -> Option<bool> {
    let own = number(raw);
    let bits = own.bits();
    if bits > 10_240 {
        return None;
    }
    if let Some(small) = own.to_u64().filter(|own| *own < 1 << 13) {
        let mut below = (2..).take_while(|d| d * d <= small);
        return Some(small > 1 && below.all(|d| small % d != 0));
    }
    let is_strong = own.is_odd() && strong(bits, &bytes(&own));
    Some(is_strong && (bits <= 64 || own.passes_lucas()))
}
/// Whether these can be the modulus and the exponent of a public key (SP 800-56B section 6.4.2.2):
/// an odd exponent above 1, and an odd modulus of up to 16384 bits with no factor below 752 that is
/// neither a prime nor the power of one.
pub fn is_public_key(n: &[u8], e: &[u8]) -> bool {
    let (n, e) = (number(n), number(e));
    let raw = bytes(&n);
    let small = |own: &u64| *own < 752;
    let factors = small_primes().into_iter().flat_map(|own| own.1);
    let has_small = factors.take_while(small).any(|own| n.div_small(own).1 == 0);
    if !n.is_odd() || !e.is_odd() || e.bits() < 2 || n.bits() < 2 || n.bits() > 16_384 || has_small
    {
        return false;
    }
    // For the power of a prime, each number to the power of it leaves that number modulo the prime,
    // so the two have a factor in common. For any other number that happens to nearly none.
    [2, 3, 5].iter().any(|own| {
        let base = Natural::from(*own as u64);
        let power = number(&public_power(&raw, &[*own], &raw));
        let (mut a, mut b) = (n.clone(), power.add(&n).sub(&base).div_rem(&n).1);
        while !b.is_zero() {
            (a, b) = (b.clone(), a.div_rem(&b).1);
        }
        a == Natural::from(1u64)
    })
}
/// Whether a number of up to 10240 bits is a safe prime: one more than twice another prime. That it
/// is one takes two powers and a test of Lucas, and nearly each number that is none fails early.
///
/// The half is a prime by the test to two and that of Lucas, which no number is known to pass
/// together without being one. The whole number is one then too, by the criterion of Pocklington:
/// two to what is one less than it is one, the half is more than its root, and three does not
/// divide it.
pub fn is_safe_prime(raw: &[u8]) -> bool {
    let whole = number(raw);
    let bits = whole.bits();
    let half = whole.shr(1);
    if !(64..=10_240).contains(&bits) || !whole.is_odd() || !half.is_odd() {
        return false;
    }
    let small = small_primes();
    let odd = |own: &Natural| !has_factor(own.limbs(), &small) && likely(&bytes(own));
    odd(&half) && odd(&whole) && half.passes_lucas()
}
/// A random prime of 2 to 4096 bits, whose two highest are set. A safe one, of at least 6 bits,
/// is one more than twice another prime.
pub fn new_prime(bits: usize, safe: bool) -> io::Result<Vec<u8>> {
    if !(if safe { 6 } else { 2 }..=4096).contains(&bits) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let one = Natural::from(1u64);
    // The other prime of a safe one has one bit less.
    let bits = if safe { bits - 1 } else { bits };
    let small = small_primes();
    loop {
        let mut raw = random::<512>()?[..bits.div_ceil(8)].to_vec();
        raw[0] &= 255 >> (raw.len() * 8 - bits);
        let highest = Natural::from(3u64).shl(bits - 2);
        let half = number(&raw)
            .combine(&highest, |a, b| a | b)
            .combine(&one, |a, b| a | b);
        let whole = half.shl(1).add(&one);
        let bad = |own: &Natural| bits > 16 && has_factor(own.limbs(), &small);
        if bad(&half) || safe && bad(&whole) {
            continue;
        }
        let good = |own: &Natural| is_prime(&bytes(own)) == Some(true);
        if good(&half) && (!safe || good(&whole)) {
            return Ok(bytes(if safe { &whole } else { &half }));
        }
    }
}

impl Rsa {
    /// A new key of 1024 to 8192 bits. Its primes are random, and making them takes a time that
    /// depends on them.
    pub fn new(bits: usize) -> io::Result<Self> {
        Self::with(bits, EXPONENT as u32)
    }
    /// The same with another public exponent, which is odd and at least 3.
    pub fn with(bits: usize, exponent: u32) -> io::Result<Self> {
        let exponent = u64::from(exponent);
        if !(1024..=8192).contains(&bits) || exponent < 3 || exponent % 2 == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (p, q) = loop {
            let (p, q) = (
                prime(bits.div_ceil(2), exponent)?,
                prime(bits / 2, exponent)?,
            );
            // Two primes near each other give the key away (FIPS 186-5 appendix A.1.3).
            let (high, low) = if p > q { (p, q) } else { (q, p) };
            if high.sub(&low).bits() > bits / 2 - 100 {
                break (high, low);
            }
        };
        Ok(Self::joined(exponent, &p, &q))
    }
    /// The key of two primes that someone else chose. None if they are no odd numbers of one size,
    /// or if the exponent has a factor that one below them has too.
    pub fn from_primes(exponent: u32, p: &[u8], q: &[u8]) -> Option<Self> {
        let one = Natural::from(1u64);
        let (p, q) = (number(p), number(q));
        let odd = |own: &Natural| own.limbs().first().is_some_and(|limb| limb & 1 == 1);
        let sound = p.bits() == q.bits() && p != q && p.bits() >= 512 && odd(&p) && odd(&q);
        if !sound || exponent < 3 || exponent % 2 == 0 {
            return None;
        }
        let own = Self::joined(u64::from(exponent), &p, &q);
        let product = number(&own.d).mul(&Natural::from(u64::from(exponent)));
        let undoes = |prime: &Natural| product.div_rem(&prime.sub(&one)).1 == one;
        (undoes(&p) && undoes(&q)).then_some(own)
    }
    fn joined(exponent: u64, p: &Natural, q: &Natural) -> Self {
        let one = Natural::from(1u64);
        let (less_p, less_q) = (p.sub(&one), q.sub(&one));
        // The least common multiple of RFC 8017 section 3.2.
        let (mut a, mut b) = (less_p.clone(), less_q.clone());
        while !b.is_zero() {
            (a, b) = (b.clone(), a.div_rem(&b).1);
        }
        let common = less_p.div_rem(&a).0.mul(&less_q);
        let d = inverse(&Natural::from(exponent), &common);
        Self {
            n: bytes(&p.mul(q)),
            e: bytes(&Natural::from(exponent)),
            dp: bytes(&d.div_rem(&less_p).1),
            dq: bytes(&d.div_rem(&less_q).1),
            qi: bytes(&inverse(q, p)),
            d: bytes(&d),
            p: bytes(p),
            q: bytes(q),
        }
    }
    /// The numbers of a key that is there, if it has its primes.
    pub fn of(key: &rsa::Private) -> Option<Self> {
        let one = Natural::from(1u64);
        let parts = key.parts()?;
        let d = number(parts.d);
        let less = |prime: &[u8]| {
            let prime = number(prime);
            (prime > one).then(|| bytes(&d.div_rem(&prime.sub(&one)).1))
        };
        Some(Self {
            n: parts.n.to_vec(),
            e: parts.e.to_be_bytes().to_vec(),
            d: parts.d.to_vec(),
            dp: less(parts.p)?,
            dq: less(parts.q)?,
            p: parts.p.to_vec(),
            q: parts.q.to_vec(),
            qi: parts.inverse.to_vec(),
        })
    }
    /// The same for a key from a file, which has the exponent for each prime too.
    pub fn is_sound_file(key: &rsa::Private) -> bool {
        let same = |own: &Self| {
            key.exponents.as_ref().is_none_or(|[dp, dq]| {
                number(dp) == number(&own.dp) && number(dq) == number(&own.dq)
            })
        };
        Self::of(key).is_some_and(|own| same(&own) && own.is_sound())
    }
    /// Whether the numbers belong together: two primes, their product, and an exponent that undoes
    /// the other one (RFC 8017 section 3.2).
    pub fn is_sound(&self) -> bool {
        let one = Natural::from(1u64);
        let [n, e, d, p, q, qi] =
            [&self.n, &self.e, &self.d, &self.p, &self.q, &self.qi].map(|own| number(own));
        if p <= one || q <= one || e <= one || p.mul(&q) != n {
            return false;
        }
        let undone = |prime: &Natural| {
            let less = prime.sub(&one);
            e.mul(&d).div_rem(&less).1 == one.div_rem(&less).1
        };
        let prime = |own: &Natural| {
            let is_odd = own.limbs()[0] & 1 == 1;
            let fits = (32..=4096).contains(&own.bits());
            is_odd && fits && strong(own.bits(), &bytes(own)) && own.passes_lucas()
        };
        undone(&p) && undone(&q) && qi.mul(&q).div_rem(&p).1 == one && prime(&p) && prime(&q)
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
        secrets(parts.map(integer).into())
    }
    /// The same inside a PrivateKeyInfo.
    pub fn info(&self) -> Vec<u8> {
        info(&[&value(6, RSA), &value(5, &[])], self.der())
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
                Key::Rsa(pair.integer().unwrap(), pair.integer().unwrap())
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
        for bits in [1024, 1025, 2048] {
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
        let made = Rsa::with(1024, 3).unwrap();
        assert_eq!(made.e, [3]);
        signs(&made.der(), Algorithm::Pkcs1(256));
        assert!(Rsa::with(1024, 1).is_err() && Rsa::with(1024, 4).is_err());
        assert!(made.is_sound());
        // One wrong number is enough.
        let wrong = |change: fn(&mut Rsa)| {
            let mut own = made.clone();
            change(&mut own);
            !own.is_sound()
        };
        assert!(wrong(|own| own.d[5] ^= 1) && wrong(|own| own.qi[5] ^= 1));
        assert!(wrong(|own| own.n[5] ^= 1) && wrong(|own| own.p = vec![1]));
        assert!(wrong(|own| own.e.clear()) && wrong(|own| own.q = own.p.clone()));
    }

    /// 2^127 - 1 and 2^255 - 19 are primes, as is 2^64 - 2^32 + 1, which is one after 32 twos.
    #[test]
    fn primes() {
        let less = |bits, n: u64| Natural::power_of_two(bits).sub(&Natural::from(n));
        for prime in [less(127, 1), less(255, 19), less(64, (1 << 32) - 1)] {
            assert!(is_strong::<4>(&bytes(&prime)));
            assert!(prime.bits() == 64 || prime.passes_lucas());
        }
        // 2047 passes the test to two, and the last one passes those to two, three, five, and seven.
        let other = Natural::power_of_two(128).add(&Natural::from(1u64));
        for odd in [
            other.clone(),
            Natural::from(2047u64),
            Natural::from(3_215_031_751u64),
        ] {
            assert!(!is_strong::<4>(&bytes(&odd)));
        }
        assert!(!other.passes_lucas());
        let small = small_primes();
        assert_eq!(
            small.iter().map(|(_, group)| group.len()).sum::<usize>(),
            1027
        );
        assert!(!has_factor(other.limbs(), &small));
        assert!(has_factor(less(127, 1).mul_small(8191).limbs(), &small));
        for (own, good) in [
            (0u64, false),
            (1, false),
            (2, true),
            (4, false),
            (8191, true),
            (8193, false),
            (65537, true),
            (3_215_031_751, false),
            (u64::MAX - 58, true),
        ] {
            assert_eq!(is_prime(&own.to_be_bytes()), Some(good), "{own}");
        }
        assert_eq!(is_prime(&[255; 1281]), None);
        for bits in [2, 3, 13, 17, 64, 65, 200] {
            let made = number(&new_prime(bits, false).unwrap());
            assert!(made.bits() == bits && made.bit(bits - 2), "{bits}");
        }
        for bits in [6, 20, 130] {
            let made = number(&new_prime(bits, true).unwrap());
            assert!(made.bits() == bits && is_prime(&bytes(&made.shr(1))) == Some(true));
        }
        assert!(new_prime(1, false).is_err() && new_prime(5, true).is_err());
    }
}
