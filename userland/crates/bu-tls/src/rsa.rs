//! RSA signatures with a private key (RFC 8017 section 5.2.1), without the
//! Chinese remainder theorem. The time depends only on the size of the key.
use super::num::{Field, Num};

/// A modulus and the two exponents, as big-endian bytes.
pub(super) struct Private {
    n: Vec<u8>,
    e: u32,
    d: Vec<u8>,
}

/// Montgomery arithmetic here needs a modulus that fills its words, as those
/// of the usual sizes do.
const SIZES: [usize; 4] = [256, 384, 512, 1024];

impl Private {
    pub(super) fn new(n: &[u8], e: u32, d: &[u8]) -> Option<Self> {
        let usual = SIZES.contains(&n.len()) && n[0] >= 128 && n[n.len() - 1] & 1 == 1;
        let small = d.len() < n.len() || d.len() == n.len() && d < n;
        (usual && small).then(|| Self {
            n: n.to_vec(),
            e,
            d: d.to_vec(),
        })
    }
    pub(super) fn size(&self) -> usize {
        self.n.len()
    }
    pub(super) fn public(&self) -> (&[u8], u32) {
        (&self.n, self.e)
    }
    /// The signature of an encoded message below the modulus.
    pub(super) fn sign(&self, encoded: &[u8]) -> Vec<u8> {
        match self.n.len() {
            256 => self.power::<32>(encoded),
            384 => self.power::<48>(encoded),
            512 => self.power::<64>(encoded),
            _ => self.power::<128>(encoded),
        }
    }
    fn power<const N: usize>(&self, encoded: &[u8]) -> Vec<u8> {
        let f = Field::<N>::new(Num::read(&self.n));
        let x = f.encode(Num::read(encoded));
        let mut r = f.one();
        for bit in Num::<N>::read(&self.d).bits() {
            r = f.square(r);
            r = r.select(f.mul(r, x), bit);
        }
        let mut out = vec![0; self.n.len()];
        f.decode(r).write(&mut out);
        out
    }
}
