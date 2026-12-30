//! RSA signatures and decryption with a private key (RFC 8017), with its primes where they are
//! there. The time depends only on the size of the key.
use super::{
    dh::{power, public_power},
    num::{product, Field, Num},
};

/// A modulus and the two exponents, as big-endian bytes.
pub struct Private {
    n: Vec<u8>,
    e: u32,
    /// As long as the modulus.
    d: Vec<u8>,
    /// The primes, the inverse of the second modulo the first, and the exponent for each. Each is
    /// as long as half the modulus. A key of another shape has no exponents here, and signs
    /// without the primes.
    halves: Option<[Vec<u8>; 5]>,
}
/// The numbers of a key as big-endian bytes, the last three as `Private::with` has them.
pub struct Parts<'a> {
    pub n: &'a [u8],
    pub e: u32,
    pub d: &'a [u8],
    pub p: &'a [u8],
    pub q: &'a [u8],
    pub inverse: &'a [u8],
}
impl Drop for Private {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.d);
        let halves = self.halves.iter_mut().flatten();
        halves.for_each(|half| bu_sys::wipe(half));
    }
}

impl Private {
    /// A key of 1024 to 8192 bits.
    pub fn new(n: &[u8], e: u32, d: &[u8]) -> Option<Self> {
        let usual = (128..=1024).contains(&n.len()) && n[0] > 0 && n[n.len() - 1] & 1 == 1;
        let small = d.len() < n.len() || d.len() == n.len() && d < n;
        (usual && small).then(|| Self {
            n: n.to_vec(),
            e,
            d: [&vec![0; n.len() - d.len()][..], d].concat(),
            halves: None,
        })
    }
    /// The same key with its two primes, and the inverse of the second one modulo the first one,
    /// which make a signature four times as fast. A key of another shape signs without them.
    pub fn with(mut self, p: &[u8], q: &[u8], inverse: &[u8]) -> Self {
        let size = self.n.len() / 2;
        let usual =
            |prime: &[u8]| prime.len() == size && prime[0] & 128 != 0 && prime[size - 1] & 1 == 1;
        let known = [128, 192, 256].contains(&size) && self.n.len() == 2 * size;
        let quick = known && usual(p) && usual(q) && inverse.len() <= size && self.e > 1;
        let [one, two] = [p, q].map(|prime| match size {
            _ if !quick => Vec::new(),
            128 => shortened::<16>(prime, &self.d),
            192 => shortened::<24>(prime, &self.d),
            _ => shortened::<32>(prime, &self.d),
        });
        let zeros = vec![0; p.len().saturating_sub(inverse.len())];
        let inverse = [&zeros[..], inverse].concat();
        self.halves = Some([p.to_vec(), q.to_vec(), inverse, one, two]);
        self
    }
    /// All of its numbers, if the primes are there.
    pub fn parts(&self) -> Option<Parts<'_>> {
        let [p, q, inverse, ..] = self.halves.as_ref()?;
        Some(Parts {
            n: &self.n,
            e: self.e,
            d: &self.d,
            p,
            q,
            inverse,
        })
    }
    /// The halves of a key whose shape lets them sign.
    fn quick(&self) -> Option<&[Vec<u8>; 5]> {
        self.halves.as_ref().filter(|own| !own[3].is_empty())
    }
    pub fn bits(&self) -> usize {
        8 * self.n.len() - self.n[0].leading_zeros() as usize
    }
    pub fn public(&self) -> (&[u8], u32) {
        (&self.n, self.e)
    }
    /// The signature of an encoded message below the modulus.
    pub fn sign(&self, encoded: &[u8]) -> Vec<u8> {
        let own = self.quick().filter(|_| encoded.len() == self.n.len());
        let quick = own.map(|own| match own[0].len() {
            128 => joined::<16>(own, encoded),
            192 => joined::<24>(own, encoded),
            _ => joined::<32>(own, encoded),
        });
        // Who gets a signature that is right modulo one prime alone can compute that prime. So one
        // that a fault of the machine or a wrong number in the file changed never leaves here.
        let right = |own: &Vec<u8>| public_power(&self.n, own, &self.e.to_be_bytes()) == encoded;
        let quick = quick.filter(right);
        quick.unwrap_or_else(|| power(&self.n, encoded, &self.d))
    }
    /// What is in a message that is encrypted with padding of type 2 (RFC 8017 section 7.2.2).
    /// Every fault looks the same.
    pub fn decrypt(&self, message: &[u8]) -> Option<Vec<u8>> {
        let zeros = message.iter().take_while(|b| **b == 0).count();
        let message = &message[zeros..];
        let size = self.n.len();
        if (message.len(), message) >= (size, &self.n) {
            return None;
        }
        let mut whole = self.sign(&[&vec![0; size - message.len()][..], message].concat());
        // Where the first zero behind the first two bytes is, found without a branch.
        let (mut end, mut found) = (0, 0);
        for (i, b) in whole.iter().enumerate().skip(2) {
            let zero = usize::from(std::hint::black_box(*b) == 0) & (1 - found);
            end |= i * zero;
            found |= zero;
        }
        let right = (whole[0] == 0) & (whole[1] == 2) & (found == 1) & (end >= 10);
        let own = right.then(|| whole[end + 1..].to_vec());
        bu_sys::wipe(&mut whole);
        own
    }
}
/// The exponent modulo one less than a prime.
fn shortened<const N: usize>(prime: &[u8], d: &[u8]) -> Vec<u8> {
    // Nothing but additions has an even modulus.
    let f = Field::<N>::new(Num::read(prime).sub(Num::ONE).0);
    let mut out = vec![0; 8 * N];
    f.whole(d.iter().copied()).write(&mut out);
    out
}
/// The signature from those modulo each prime (section 5.1.2), whose primes take all bits of
/// their limbs. Nothing here depends on a secret but the numbers.
fn joined<const N: usize>(own: &[Vec<u8>; 5], encoded: &[u8]) -> Vec<u8> {
    let [p, q, inverse, short, other] = own;
    let (high, low) = encoded.split_at(encoded.len() / 2);
    let modulo = |prime: &[u8], exponent: &[u8]| {
        let f = Field::<N>::new(Num::read(prime));
        let high = f.encode(Num::read(high));
        let own = f.add(high, Num::read(low).reduce(0, f.m));
        let exponent = Num::<N>::read(exponent);
        let own = f.decode(f.secret_power(f.encode(own), exponent.bits()));
        (f, own)
    };
    let ((f, one), (g, two)) = (modulo(p, short), modulo(q, other));
    let apart = f.sub(one, two.reduce(0, f.m));
    let times = f.mul(f.encode(apart), Num::read(inverse));
    let (low, high) = product(times, g.m, two);
    let mut out = vec![0; 16 * N];
    let (one, two) = out.split_at_mut(8 * N);
    high.write(one);
    low.write(two);
    out
}

#[test]
fn primes_change_no_signature() {
    let texts = super::pem::texts(include_bytes!("../tests/data/rsa.pem"));
    assert_eq!(texts.len(), 3);
    for (_, text) in texts {
        let raw = super::pem::decode(text).unwrap();
        let mut seq = super::der::Der::sequence(&raw).unwrap();
        seq.read(2).unwrap();
        let mut next = || seq.integer().unwrap();
        let (n, e, d, p, q) = (next(), next(), next(), next(), next());
        let (_, _, inverse) = (next(), next(), next());
        assert_eq!(e, [1, 0, 1]);
        let key = || Private::new(n, 65537, d).unwrap();
        let mut largest = n.to_vec();
        *largest.last_mut().unwrap() -= 1;
        let mut low = vec![0; n.len()];
        low[n.len() - 1] = 2;
        let mut encoded = vec![0xff; n.len()];
        encoded[0] = 0;
        let all = [encoded, largest, low, [&[0; 3], p, &q[3..]].concat()];
        let some = if p.len() == 128 { 4 } else { 1 };
        for (i, encoded) in all.into_iter().take(some).enumerate() {
            let plain = key().sign(&encoded);
            let own = key().with(p, q, inverse);
            let halves = own.halves.as_ref().unwrap();
            let quick = match p.len() {
                128 => joined::<16>(halves, &encoded),
                192 => joined::<24>(halves, &encoded),
                _ => joined::<32>(halves, &encoded),
            };
            assert!(quick == plain && own.sign(&encoded) == plain);
            assert!(public_power(n, &plain, &[1, 0, 1]) == encoded);
            if i != 1 {
                continue;
            }
            // A wrong number gives a right signature too.
            let mut wrong = p.to_vec();
            wrong[9] ^= 4;
            for own in [key().with(&wrong, q, inverse), key().with(q, p, inverse)] {
                assert!(own.quick().is_some() && own.sign(&encoded) == plain);
            }
        }
        assert!(key().with(&p[1..], q, inverse).quick().is_none());
        let own = key().with(p, q, inverse);
        let padded = |kind: u8, fill: usize| {
            let mut whole = vec![7; n.len()];
            (whole[0], whole[1], whole[2 + fill]) = (0, kind, 0);
            own.decrypt(&public_power(n, &whole, &[1, 0, 1]))
        };
        assert_eq!(padded(2, 8), Some(vec![7; n.len() - 11]));
        assert!(padded(2, 7).is_none() && padded(1, 8).is_none() && own.decrypt(n).is_none());
    }
}
