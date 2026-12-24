//! RSA signatures with a private key (RFC 8017 section 5.2.1), without the
//! Chinese remainder theorem. The time depends only on the size of the key.

/// A modulus and the two exponents, as big-endian bytes.
pub(super) struct Private {
    n: Vec<u8>,
    e: u32,
    /// As long as the modulus.
    d: Vec<u8>,
}

impl Private {
    /// A key of 1024 to 8192 bits.
    pub(super) fn new(n: &[u8], e: u32, d: &[u8]) -> Option<Self> {
        let usual = (128..=1024).contains(&n.len()) && n[0] > 0 && n[n.len() - 1] & 1 == 1;
        let small = d.len() < n.len() || d.len() == n.len() && d < n;
        (usual && small).then(|| Self {
            n: n.to_vec(),
            e,
            d: [&vec![0; n.len() - d.len()][..], d].concat(),
        })
    }
    pub(super) fn bits(&self) -> usize {
        8 * self.n.len() - self.n[0].leading_zeros() as usize
    }
    pub(super) fn public(&self) -> (&[u8], u32) {
        (&self.n, self.e)
    }
    /// The signature of an encoded message below the modulus.
    pub(super) fn sign(&self, encoded: &[u8]) -> Vec<u8> {
        super::dh::power(&self.n, encoded, &self.d)
    }
}
