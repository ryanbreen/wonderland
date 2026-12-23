//! Fixed-width integers and Montgomery arithmetic whose timing does not depend
//! on the values. Limbs are little-endian. Curves and RSA private keys share it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Num<const N: usize>(pub(super) [u64; N]);

impl<const N: usize> Num<N> {
    pub(super) const ZERO: Self = Self([0; N]);
    pub(super) const ONE: Self = {
        let mut limbs = [0; N];
        limbs[0] = 1;
        Self(limbs)
    };

    pub(super) fn read(bytes: &[u8]) -> Self {
        let mut out = Self::ZERO;
        for (word, chunk) in out.0.iter_mut().zip(bytes.rchunks(8)) {
            *word = chunk.iter().fold(0, |v, &b| v << 8 | u64::from(b));
        }
        out
    }

    pub(super) fn write(self, bytes: &mut [u8]) {
        for (chunk, word) in bytes.rchunks_exact_mut(8).zip(self.0) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
    }

    pub(super) fn bits(self) -> impl Iterator<Item = u64> {
        self.0
            .into_iter()
            .rev()
            .flat_map(|x| (0..64).rev().map(move |i| x >> i & 1))
    }

    pub(super) fn zero_bit(self) -> u64 {
        let v = self.0.into_iter().fold(0, |a, b| a | b);
        1 ^ ((v | v.wrapping_neg()) >> 63)
    }

    pub(super) fn select(self, other: Self, bit: u64) -> Self {
        // Keep the mask opaque so the optimizer cannot turn selection
        // back into a branch on the scalar or a carry.
        let mask = std::hint::black_box(bit.wrapping_neg());
        Self(std::array::from_fn(|i| {
            self.0[i] ^ ((self.0[i] ^ other.0[i]) & mask)
        }))
    }

    pub(super) fn sub(self, rhs: Self) -> (Self, u64) {
        let mut borrow = 0;
        let words = std::array::from_fn(|i| {
            let d = i128::from(self.0[i])
                .wrapping_sub(i128::from(rhs.0[i]))
                .wrapping_sub(borrow);
            borrow = -(d >> 64);
            d as u64
        });
        (Self(words), borrow as u64)
    }

    // The full value (top * R + self) is below 2m, where R = 2^(64N).
    pub(super) fn reduce(self, top: u64, m: Self) -> Self {
        let (difference, borrow) = self.sub(m);
        difference.select(self, borrow & (top ^ 1))
    }

    pub(super) fn add_mod(self, b: Self, m: Self) -> Self {
        let mut carry = 0;
        let words = std::array::from_fn(|i| {
            let sum = u128::from(self.0[i])
                .wrapping_add(u128::from(b.0[i]))
                .wrapping_add(carry);
            carry = sum >> 64;
            sum as u64
        });
        Self(words).reduce(carry as u64, m)
    }
}

pub(super) struct Field<const N: usize> {
    pub(super) m: Num<N>,
    factor: u64,
}

impl<const N: usize> Field<N> {
    pub(super) const fn new(m: Num<N>) -> Self {
        // Newton iteration doubles the number of correct inverse bits.
        let mut inv = 1u64;
        let mut i = 0;
        while i < 6 {
            inv = inv.wrapping_mul(2u64.wrapping_sub(m.0[0].wrapping_mul(inv)));
            i += 1;
        }
        Self {
            m,
            factor: inv.wrapping_neg(),
        }
    }

    pub(super) fn one(&self) -> Num<N> {
        // Each modulus has its top bit set, so R mod m = R - m.
        Num::ZERO.sub(self.m).0
    }

    pub(super) fn encode(&self, mut x: Num<N>) -> Num<N> {
        for _ in 0..64 * N {
            x = self.add(x, x);
        }
        x
    }

    pub(super) fn decode(&self, x: Num<N>) -> Num<N> {
        self.mul(x, Num::ONE)
    }

    pub(super) fn add(&self, a: Num<N>, b: Num<N>) -> Num<N> {
        a.add_mod(b, self.m)
    }

    pub(super) fn sub(&self, a: Num<N>, b: Num<N>) -> Num<N> {
        let (d, borrow) = a.sub(b);
        // Subtract R-m on underflow, which adds m modulo R.
        d.select(d.sub(self.one()).0, borrow)
    }

    // Montgomery product a*b/R. Each round adds one column of a*b,
    // then a multiple of m that clears the low limb. Shift out that
    // limb unconditionally. The accumulator stays below 2m.
    pub(super) fn mul(&self, a: Num<N>, b: Num<N>) -> Num<N> {
        // (2^64-1)^2 + 2(2^64-1) fits exactly. Explicit wrapping
        // operations keep overflow checks out of the secret path.
        fn mac(a: u64, b: u64, c: u64, carry: u128) -> u128 {
            (u128::from(a) * u128::from(b))
                .wrapping_add(u128::from(c))
                .wrapping_add(carry)
        }
        let mut t = [0u64; N];
        let mut high = 0u128;
        for word in b.0 {
            let mut carry = 0;
            for (dst, x) in t.iter_mut().zip(a.0) {
                let v = mac(x, word, *dst, carry);
                *dst = v as u64;
                carry = v >> 64;
            }
            high = high.wrapping_add(carry);
            let q = t[0].wrapping_mul(self.factor);
            carry = mac(q, self.m.0[0], t[0], 0) >> 64;
            for i in 1..N {
                let v = mac(q, self.m.0[i], t[i], carry);
                t[i - 1] = v as u64;
                carry = v >> 64;
            }
            high = high.wrapping_add(carry);
            t[N - 1] = high as u64;
            high >>= 64;
        }
        Num(t).reduce(high as u64, self.m)
    }

    pub(super) fn square(&self, a: Num<N>) -> Num<N> {
        self.mul(a, a)
    }
    pub(super) fn twice(&self, a: Num<N>) -> Num<N> {
        self.add(a, a)
    }
    pub(super) fn triple(&self, a: Num<N>) -> Num<N> {
        self.add(self.twice(a), a)
    }

    pub(super) fn inverse(&self, a: Num<N>) -> Num<N> {
        let mut r = self.one();
        let exponent = self.m.sub(Num::ONE).0.sub(Num::ONE).0;
        for bit in exponent.bits() {
            r = self.square(r);
            if bit != 0 {
                // Only the fixed, public exponent m-2.
                r = self.mul(r, a);
            }
        }
        r
    }
}
