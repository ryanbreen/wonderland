//! Signatures of DSA (FIPS 186-4 sections 4.6 and 4.7).
use super::dh::{self, product};
use bu_num::Natural;
use std::io;

/// A public key: the two primes, the generator, and the number that belongs to the private one, as
/// big-endian bytes without zeros in front.
#[derive(Clone, Copy)]
pub struct Key<'a> {
    pub p: &'a [u8],
    pub q: &'a [u8],
    pub g: &'a [u8],
    pub y: &'a [u8],
}

fn number(bytes: &[u8]) -> Natural {
    let limb = |part: &[u8]| part.iter().fold(0, |n, b| n << 8 | u64::from(*b));
    Natural::new(bytes.rchunks(8).map(limb).collect())
}
fn bytes(x: &Natural) -> Vec<u8> {
    let mut out: Vec<u8> = x
        .limbs()
        .iter()
        .rev()
        .flat_map(|l| l.to_be_bytes())
        .collect();
    let zeros = out.iter().take_while(|b| **b == 0).count();
    out.drain(..zeros);
    out
}
fn below(a: &[u8], b: &[u8]) -> bool {
    a.first().is_some_and(|b| *b != 0) && (a.len(), a) < (b.len(), b)
}

impl Key<'_> {
    /// Whether these can be the numbers of a key: a field of 512 to 16384 bits, and an order of
    /// 160 to 512 bits.
    pub fn sound(&self) -> bool {
        let odd = |number: &[u8]| number.last().is_some_and(|b| b & 1 == 1);
        let sizes = (64..=2048).contains(&self.p.len()) && (20..=64).contains(&self.q.len());
        let small = |x: &[u8]| below(x, self.p) && x != [1];
        sizes
            && odd(self.p)
            && odd(self.q)
            && below(self.q, self.p)
            && small(self.g)
            && small(self.y)
    }
    /// The leftmost bits of a digest, as many as the order has, modulo the order.
    fn shortened(&self, digest: &[u8]) -> Vec<u8> {
        let bits = 8 * self.q.len() - self.q[0].leading_zeros() as usize;
        let size = digest.len().min(bits.div_ceil(8));
        let mut z = number(&digest[..size]);
        if 8 * size > bits {
            z = z.shr(8 * size - bits);
        }
        bytes(&z.div_rem(&number(self.q)).1)
    }
    /// The two numbers of the signature of a digest with the private number `x`. None if they are
    /// not those of a key. The time depends on the sizes alone.
    pub fn sign(&self, x: &[u8], digest: &[u8]) -> io::Result<Option<[Vec<u8>; 2]>> {
        let Self { p, q, g, .. } = *self;
        if !self.sound() || !below(x, q) {
            return Ok(None);
        }
        let z = self.shortened(digest);
        let two = bytes(&number(q).sub(&Natural::new(vec![2])));
        loop {
            // A random number below the order. What is not one tells nothing about the next.
            let mut k = super::random::<64>()?[..q.len()].to_vec();
            k[0] &= 255 >> q[0].leading_zeros();
            if k[..] >= *q || k.iter().all(|b| *b == 0) {
                continue;
            }
            // The first number tells what this power is, so it is no secret.
            let power = number(&dh::power(p, g, &k));
            let r = bytes(&power.div_rem(&number(q)).1);
            // The order is a prime, so this power is the inverse.
            let mut inverse = dh::power(q, &k, &two);
            let mut less = dh::less_times(q, &[], x, &r);
            let mut sum = dh::less_times(q, &z, &less, &[1]);
            let s = product(q, &inverse, &sum);
            for own in [&mut k, &mut inverse, &mut less, &mut sum] {
                bu_sys::wipe(own);
            }
            super::clear_stack();
            let s = bytes(&number(&s));
            if !r.is_empty() && !s.is_empty() {
                return Ok(Some([r, s]));
            }
        }
    }
    /// Whether this key made the signature, two numbers without zeros in front, of a digest.
    pub fn verify(&self, digest: &[u8], r: &[u8], s: &[u8]) -> bool {
        let Self { p, q, g, y } = *self;
        if !self.sound() || !below(r, q) || !below(s, q) {
            return false;
        }
        let order = number(q);
        let z = self.shortened(digest);
        let two = bytes(&order.sub(&Natural::new(vec![2])));
        // The order is a prime, so this power is the inverse.
        let w = dh::public_power(q, s, &two);
        let power = |base: &[u8], times: &[u8]| {
            let exponent = product(q, times, &w);
            match exponent.iter().all(|b| *b == 0) {
                true => vec![1],
                false => dh::public_power(p, base, &exponent),
            }
        };
        let v = product(p, &power(g, &z), &power(y, r));
        number(&v).div_rem(&order).1 == number(r)
    }
}

/// The key of RFC 6979 appendix A.2.1: what it signs holds for that text, and for no other.
#[test]
fn signs_and_checks() {
    let bytes = super::bytes;
    let p = bytes(concat!(
        "86f5ca03dcfeb225063ff830a0c769b9dd9d6153ad91d7ce27f787c43278b447e6533b86b18bed6e",
        "8a48b784a14c252c5be0dbf60b86d6385bd2f12fb763ed8873abfd3f5ba2e0a8c0a59082eac05693",
        "5e529daf7c610467899c77adedfc846c881870b7b19b2b58f9be0521a17002e3bdd6b86685ee90b3",
        "d9a1b02b782b1779",
    ));
    let q = bytes("996f967f6c8e388d9e28d01e205fba957a5698b1");
    let g = bytes(concat!(
        "07b0f92546150b62514bb771e2a0c0ce387f03bda6c56b505209ff25fd3c133d89bbcd97e904e091",
        "14d9a7defdeadfc9078ea544d2e401aeecc40bb9fbbf78fd87995a10a1c27cb7789b594ba7efb5c4",
        "326a9fe59a070e136db77175464adca417be5dce2f40d10a46a3a3943f26ab7fd9c0398ff8c76ee0",
        "a56826a8a88f1dbd",
    ));
    let x = bytes("411602cb19a6ccc34494d79d98ef1e7ed5af25f7");
    let y = bytes(concat!(
        "5df5e01ded31d0297e274e1691c192fe5868fef9e19a84776454b100cf16f65392195a38b90523e2",
        "542ee61871c0440cb87c322fc4b4d2ec5e1e7ec766e1be8d4ce935437dc11c3c8fd426338933ebfe",
        "739cb3465f4d3668c5e473508253b1e682f65cbdc4fae93c2ea212390e54905a86e2223170b44eaa",
        "7da5dd9ffcfb7f3b",
    ));
    let own = Key {
        p: &p,
        q: &q,
        g: &g,
        y: &y,
    };
    for size in [20, 32, 64] {
        let mut digest = vec![0xa7; size];
        let [r, s] = own.sign(&x, &digest).unwrap().unwrap();
        assert!(own.verify(&digest, &r, &s));
        digest[3] ^= 1;
        assert!(!own.verify(&digest, &r, &s));
    }
    assert!(own.sign(&q, &[1; 20]).unwrap().is_none());
}
