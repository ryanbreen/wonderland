//! Fixed-width integers and Montgomery arithmetic whose timing does not depend
//! on the values. Limbs are little-endian. Curves and RSA private keys share it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Num<const N: usize>(pub [u64; N]);

impl<const N: usize> Num<N> {
    pub const ZERO: Self = Self([0; N]);
    pub const ONE: Self = {
        let mut limbs = [0; N];
        limbs[0] = 1;
        Self(limbs)
    };

    /// A constant from its digits in base 16. It has as many as the limbs take.
    pub const fn hex(text: &str) -> Self {
        let text = text.as_bytes();
        assert!(text.len() <= 16 * N);
        let mut limbs = [0; N];
        let mut i = 0;
        while i < text.len() {
            let digit = match text[text.len() - 1 - i] {
                b @ b'0'..=b'9' => b - b'0',
                b @ b'a'..=b'f' => b - b'a' + 10,
                _ => panic!("not a digit"),
            };
            limbs[i / 16] |= (digit as u64) << (4 * (i % 16));
            i += 1;
        }
        Self(limbs)
    }

    pub fn read(bytes: &[u8]) -> Self {
        let mut out = Self::ZERO;
        for (word, chunk) in out.0.iter_mut().zip(bytes.rchunks(8)) {
            *word = chunk.iter().fold(0, |v, &b| v << 8 | u64::from(b));
        }
        out
    }

    pub fn write(self, bytes: &mut [u8]) {
        for (chunk, word) in bytes.rchunks_exact_mut(8).zip(self.0) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
    }

    pub fn bits(self) -> impl Iterator<Item = u64> {
        self.0
            .into_iter()
            .rev()
            .flat_map(|x| (0..64).rev().map(move |i| x >> i & 1))
    }

    pub fn zero_bit(self) -> u64 {
        let v = self.0.into_iter().fold(0, |a, b| a | b);
        1 ^ ((v | v.wrapping_neg()) >> 63)
    }

    pub fn select(self, other: Self, bit: u64) -> Self {
        // Keep the mask opaque so the optimizer cannot turn selection
        // back into a branch on the scalar or a carry.
        let mask = std::hint::black_box(bit.wrapping_neg());
        Self(std::array::from_fn(|i| {
            self.0[i] ^ ((self.0[i] ^ other.0[i]) & mask)
        }))
    }

    pub fn sub(self, rhs: Self) -> (Self, u64) {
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
    pub fn reduce(self, top: u64, m: Self) -> Self {
        let (difference, borrow) = self.sub(m);
        difference.select(self, borrow & (top ^ 1))
    }

    pub fn add_mod(self, b: Self, m: Self) -> Self {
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

pub struct Field<const N: usize> {
    pub m: Num<N>,
    factor: u64,
    /// R, the first number that does not fit, less the modulus. To subtract
    /// this is to add the modulus.
    wrap: Num<N>,
    /// R modulo the modulus, which stands for one.
    one: Num<N>,
}

impl<const N: usize> Field<N> {
    pub const fn new(m: Num<N>) -> Self {
        // Newton iteration doubles the number of correct inverse bits.
        let mut inv = 1u64;
        let mut i = 0;
        while i < 6 {
            inv = inv.wrapping_mul(2u64.wrapping_sub(m.0[0].wrapping_mul(inv)));
            i += 1;
        }
        let wrap = less(&[0; N], &m.0).0;
        let mut one = wrap;
        // Any modulus of whole limbs is above R/2. Take a smaller one away as
        // often as it takes, from its highest bit down. All of this is public.
        let mut zeros = 0;
        while m.0[N - 1 - zeros / 64] >> (63 - zeros % 64) & 1 == 0 {
            zeros += 1;
        }
        if zeros > 0 {
            one = Num::<N>::ONE.0;
            let mut i = 0;
            while i < 64 * N {
                one = doubled(&one, &m.0);
                i += 1;
            }
        }
        Self {
            m,
            factor: inv.wrapping_neg(),
            wrap: Num(wrap),
            one: Num(one),
        }
    }

    pub fn one(&self) -> Num<N> {
        self.one
    }

    /// R times a number, modulo the modulus.
    pub fn encode(&self, x: Num<N>) -> Num<N> {
        // Square what stands for a power of two, and double it, until that is R.
        let mut r = self.one();
        for i in (0..=(64 * N).ilog2()).rev() {
            r = self.square(r);
            if (64 * N) >> i & 1 == 1 {
                r = self.twice(r);
            }
        }
        self.mul(x, r)
    }
    /// The same for a constant.
    pub const fn encoded(&self, x: Num<N>) -> Num<N> {
        let mut x = x.0;
        let mut i = 0;
        while i < 64 * N {
            x = doubled(&x, &self.m.0);
            i += 1;
        }
        Num(x)
    }

    pub fn decode(&self, x: Num<N>) -> Num<N> {
        self.mul(x, Num::ONE)
    }

    pub fn add(&self, a: Num<N>, b: Num<N>) -> Num<N> {
        a.add_mod(b, self.m)
    }

    pub fn sub(&self, a: Num<N>, b: Num<N>) -> Num<N> {
        let (d, borrow) = a.sub(b);
        // Subtract R-m on underflow, which adds m modulo R.
        d.select(d.sub(self.wrap).0, borrow)
    }

    // Montgomery product a*b/R. Each round adds one column of a*b,
    // then a multiple of m that clears the low limb. Shift out that
    // limb unconditionally. The accumulator stays below 2m.
    pub fn mul(&self, a: Num<N>, b: Num<N>) -> Num<N> {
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

    pub fn square(&self, a: Num<N>) -> Num<N> {
        self.mul(a, a)
    }
    pub fn twice(&self, a: Num<N>) -> Num<N> {
        self.add(a, a)
    }
    pub fn triple(&self, a: Num<N>) -> Num<N> {
        self.add(self.twice(a), a)
    }

    pub fn negative(&self, a: Num<N>) -> Num<N> {
        self.sub(Num::ZERO, a)
    }
    /// A power whose exponent is public.
    pub fn power(&self, a: Num<N>, exponent: Num<N>) -> Num<N> {
        let mut powers = [self.one(); 16];
        for i in 1..16 {
            powers[i] = self.mul(powers[i - 1], a);
        }
        let digit = |i: &usize| (exponent.0[i / 16] >> (4 * (i % 16)) & 15) as usize;
        let mut r = self.one();
        for i in (0..16 * N).rev().skip_while(|i| digit(i) == 0) {
            for _ in 0..4 {
                r = self.square(r);
            }
            if digit(&i) != 0 {
                r = self.mul(r, powers[digit(&i)]);
            }
        }
        r
    }
    /// A power whose exponent is public and small, but above zero.
    pub fn small_power(&self, a: Num<N>, exponent: u32) -> Num<N> {
        (0..exponent.ilog2()).rev().fold(a, |r, i| {
            let r = self.square(r);
            if exponent >> i & 1 == 1 {
                self.mul(r, a)
            } else {
                r
            }
        })
    }
    /// A power whose exponent of these bits, the highest first, is secret.
    pub fn secret_power(&self, a: Num<N>, mut exponent: impl Iterator<Item = u64>) -> Num<N> {
        let mut powers = [self.one(); 16];
        for i in 1..16 {
            powers[i] = self.mul(powers[i - 1], a);
        }
        let mut r = self.one();
        loop {
            // Four bits at a time, or what is left. How many there are is public.
            let (mut digit, mut count) = (0, 0);
            for bit in exponent.by_ref().take(4) {
                digit = digit << 1 | bit;
                count += 1;
            }
            if count == 0 {
                return r;
            }
            for _ in 0..count {
                r = self.square(r);
            }
            // Every entry is read, so that no address tells which one it is.
            let mut power = powers[0];
            for (i, other) in (0..).zip(&powers) {
                let differs: u64 = digit ^ i;
                let same = 1 ^ (differs | differs.wrapping_neg()) >> 63;
                power = power.select(*other, same);
            }
            r = self.mul(r, power);
        }
    }
    /// The inverse, for a prime modulus.
    pub fn inverse(&self, a: Num<N>) -> Num<N> {
        self.power(a, self.m.sub(Num::ONE).0.sub(Num::ONE).0)
    }
    /// A number of any size modulo this one, in constant time for its size.
    pub fn whole(&self, bytes: impl IntoIterator<Item = u8>) -> Num<N> {
        let mut k = Num::ZERO;
        for byte in bytes {
            for i in (0..8).rev() {
                k = self.add(k, k);
                k = k.select(self.add(k, Num::ONE), u64::from(byte >> i & 1));
            }
        }
        k
    }
}

/// The two halves of a * b + c, the lower one first.
pub fn product<const N: usize>(a: Num<N>, b: Num<N>, c: Num<N>) -> (Num<N>, Num<N>) {
    let (mut low, mut high) = (c.0, [0; N]);
    for (i, word) in b.0.into_iter().enumerate() {
        let mut carry = 0u128;
        for (j, x) in a.0.into_iter().enumerate() {
            let at = match i + j {
                k if k < N => &mut low[k],
                k => &mut high[k - N],
            };
            let v = (u128::from(x) * u128::from(word))
                .wrapping_add(u128::from(*at))
                .wrapping_add(carry);
            *at = v as u64;
            carry = v >> 64;
        }
        // Nothing is there yet but what c carries on, which goes into `high` below.
        high[i] = carry as u64;
    }
    (Num(low), Num(high))
}
/// The difference modulo R, and whether it is below zero.
const fn less<const N: usize>(a: &[u64; N], b: &[u64; N]) -> ([u64; N], bool) {
    let mut out = [0; N];
    let mut borrow = false;
    let mut i = 0;
    while i < N {
        let (d, first) = a[i].overflowing_sub(b[i]);
        let (d, second) = d.overflowing_sub(borrow as u64);
        out[i] = d;
        borrow = first | second;
        i += 1;
    }
    (out, borrow)
}
/// Twice a public number below the modulus, modulo that.
const fn doubled<const N: usize>(a: &[u64; N], m: &[u64; N]) -> [u64; N] {
    let mut twice = [0; N];
    let mut carry = 0;
    let mut i = 0;
    while i < N {
        twice[i] = a[i] << 1 | carry;
        carry = a[i] >> 63;
        i += 1;
    }
    match less(&twice, m) {
        (_, true) if carry == 0 => twice,
        (d, _) => d,
    }
}
