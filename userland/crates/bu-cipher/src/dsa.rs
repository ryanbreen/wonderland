//! Signatures of DSA (FIPS 186-4 section 4.7), to check only. All numbers here are public.
use super::dh;
use bu_num::Natural;

/// A public key: the two primes, the generator, and the number that belongs to the private one, as
/// big-endian bytes without zeros in front.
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
fn below(a: &[u8], b: &[u8]) -> bool {
    a.first().is_some_and(|b| *b != 0) && (a.len(), a) < (b.len(), b)
}
fn product(m: &[u8], a: &[u8], b: &[u8]) -> Vec<u8> {
    let less = dh::less_times(m, &[], a, b);
    dh::less_times(m, &[], &less, &[1])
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
    /// Whether this key made the signature, two numbers without zeros in front, of a digest.
    pub fn verify(&self, digest: &[u8], r: &[u8], s: &[u8]) -> bool {
        let Self { p, q, g, y } = *self;
        if !self.sound() || !below(r, q) || !below(s, q) {
            return false;
        }
        // The leftmost bits of the digest, as many as the order has.
        let zeros = q[0].leading_zeros() as usize;
        let bits = 8 * q.len() - zeros;
        let mut z = number(&digest[..digest.len().min(bits.div_ceil(8))]);
        let have = 8 * digest.len().min(bits.div_ceil(8));
        if have > bits {
            z = z.shr(have - bits);
        }
        let order = number(q);
        let bytes = |x: &Natural| {
            let mut out: Vec<u8> = x.limbs().iter().rev().flat_map(|l| l.to_be_bytes()).collect();
            let zeros = out.iter().take_while(|b| **b == 0).count();
            out.drain(..zeros);
            out
        };
        let z = bytes(&z.div_rem(&order).1);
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
