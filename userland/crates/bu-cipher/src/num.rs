//! Fixed-width integers and Montgomery arithmetic whose timing does not depend
//! on the values. Limbs are little-endian. Curves and RSA private keys share it.
use bu_sys::{
    four,
    products::{self, add_rows, chain, Chain},
    Settled,
};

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

    /// These limbs, where that is how many a number has.
    #[inline(always)]
    fn of<const M: usize>(limbs: [u64; M]) -> Self {
        Self(std::array::from_fn(|i| limbs[i]))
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
        let mask = mask(bit);
        Self(std::array::from_fn(|i| {
            self.0[i] ^ ((self.0[i] ^ other.0[i]) & mask)
        }))
    }

    /// Half of a number with this bit above it.
    fn halved(self, carry: u64) -> Self {
        let above = |i: usize| self.0.get(i + 1).map_or(carry, |limb| *limb);
        Self(std::array::from_fn(|i| self.0[i] >> 1 | above(i) << 63))
    }

    pub fn sub(self, rhs: Self) -> (Self, u64) {
        let (words, borrow) = less(&self.0, &rhs.0);
        (Self(words), u64::from(borrow))
    }

    // The full value (top * R + self) is below 2m, where R = 2^(64N).
    #[inline(always)]
    pub fn reduce(self, top: u64, m: Self) -> Self {
        if Self::HAS_CHAINS {
            let mut out = Self::ZERO;
            out.set_reduced(&self, top, &m);
            return out;
        }
        let (difference, borrow) = self.sub(m);
        difference.select(self, borrow & (top ^ 1))
    }

    /// Whether the carries of this many limbs go along in the flags.
    const HAS_CHAINS: bool = cfg!(target_arch = "x86_64") && N >= 8 && N % 4 == 0;

    /// Become `a`, reduced in the same way. All the steps go from limb to limb: a vector of several
    /// has to wait until single limbs that were just stored are in the cache.
    #[inline(always)]
    fn set_reduced(&mut self, a: &Self, top: u64, m: &Self) {
        let is_below = chain(Chain::Compare, &mut [], &a.0, &m.0);
        let m = m.masked(1 ^ (is_below & (top ^ 1)));
        chain(Chain::Subtract, &mut self.0, &a.0, &m.0);
    }
    /// The number for a one, and zero for a zero.
    #[inline(always)]
    fn masked(&self, bit: u64) -> Self {
        let mask = mask(bit);
        Self(self.0.map(|limb| limb & mask))
    }

    pub fn add_mod(self, b: Self, m: Self) -> Self {
        if Self::HAS_CHAINS {
            let (mut sum, mut out) = (Self::ZERO, Self::ZERO);
            let top = chain(Chain::Add, &mut sum.0, &self.0, &b.0);
            out.set_reduced(&sum, top, &m);
            return out;
        }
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

/// What a modulus allows for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// 2^256 - 2^224 + 2^192 + 2^96 - 1, most of whose bits need no product.
    P256,
    /// 2^384 - 2^128 - 2^96 + 2^32 - 1, which is alike.
    P384,
    /// 2^521 - 1, which needs none at all.
    P521,
    Other,
}

pub struct Field<const N: usize> {
    pub m: Num<N>,
    /// -1/m modulo 2^256.
    factor: [u64; 4],
    /// R, the first number that does not fit, less the modulus. To subtract
    /// this is to add the modulus.
    wrap: Num<N>,
    /// R modulo the modulus, which stands for one.
    one: Num<N>,
    kind: Kind,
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
            factor: cleared([1, 0, 0, 0], &m.0, inv.wrapping_neg()),
            wrap: Num(wrap),
            one: Num(one),
            kind: if N == 4
                && m.0[0] == u64::MAX
                && m.0[1] == u64::MAX >> 32
                && m.0[2] == 0
                && m.0[3] == 0xffff_ffff_0000_0001
            {
                Kind::P256
            } else if N == 6
                && m.0[0] == u64::MAX >> 32
                && m.0[1] == u64::MAX << 32
                && m.0[2] == u64::MAX - 1
                && m.0[3] & m.0[4] & m.0[5] == u64::MAX
            {
                Kind::P384
            } else if Self::is_p521(&m) {
                Kind::P521
            } else {
                Kind::Other
            },
        }
    }

    const fn is_p521(m: &Num<N>) -> bool {
        let mut i = 0;
        while i + 1 < N {
            if m.0[i] != u64::MAX {
                return false;
            }
            i += 1;
        }
        N == 9 && m.0[N - 1] == 0x1ff
    }

    pub fn one(&self) -> Num<N> {
        self.one
    }

    /// R times a number, modulo the modulus.
    pub fn encode(&self, x: Num<N>) -> Num<N> {
        self.mul(x, self.encoder())
    }
    /// R squared modulo the modulus. A product with it is R times the other number.
    pub fn encoder(&self) -> Num<N> {
        // Double what stands for one a few times, and square what that stands for until it is R.
        let squares = (64 * N).trailing_zeros().min((4 * N).ilog2());
        let r = (0..64 * N >> squares).fold(self.one(), |r, _| self.twice(r));
        (0..squares).fold(r, |r, _| self.square(r))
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
        // The number is the lower half of a product, whose upper half is zero.
        self.lowered([x.0, [0; N]])
    }

    pub fn add(&self, a: Num<N>, b: Num<N>) -> Num<N> {
        #[cfg(target_arch = "x86_64")]
        if let Some((a, b)) = self.p256(&a, &b) {
            return Num::of(four::plus_p256(a, b));
        }
        a.add_mod(b, self.m)
    }

    pub fn sub(&self, a: Num<N>, b: Num<N>) -> Num<N> {
        #[cfg(target_arch = "x86_64")]
        if let Some((a, b)) = self.p256(&a, &b) {
            return Num::of(four::minus_p256(a, b));
        }
        if Num::<N>::HAS_CHAINS {
            let (mut less, mut out) = (a, a);
            let borrow = chain(Chain::Subtract, &mut less.0, &a.0, &b.0);
            chain(Chain::Add, &mut out.0, &less.0, &self.m.masked(borrow).0);
            return out;
        }
        let (d, borrow) = a.sub(b);
        // Subtract R-m on underflow, which adds m modulo R.
        d.select(d.sub(self.wrap).0, borrow)
    }

    /// Both numbers, where P-256 has sums of its own.
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn p256<'a>(&self, a: &'a Num<N>, b: &'a Num<N>) -> Option<(&'a [u64; 4], &'a [u64; 4])> {
        if self.kind != Kind::P256 || !four::is_quick() {
            return None;
        }
        Some((a.0[..].try_into().ok()?, b.0[..].try_into().ok()?))
    }

    /// Whether whole products come first and lose the multiple of R after that, four limbs at a
    /// time. Without instructions that keep the carries, the columns below are quicker, and rows of
    /// single limbs for small numbers.
    #[inline(always)]
    fn has_fours(&self) -> bool {
        self.kind != Kind::Other || four::is_quick()
    }

    // Montgomery product a*b/R. Each round adds one column of a*b,
    // then a multiple of m that clears the low limb. Shift out that
    // limb unconditionally. The accumulator stays below 2m.
    pub fn mul(&self, a: Num<N>, b: Num<N>) -> Num<N> {
        if Num::<N>::HAS_CHAINS && four::is_quick() {
            let mut out = a;
            self.become_product(&mut out, &b);
            return out;
        }
        if let (Kind::P256, Ok(a), Ok(b)) = (self.kind, a.0[..].try_into(), b.0[..].try_into()) {
            return Num::of(four::times_p256(a, b));
        }
        if self.has_fours() {
            return self.lowered(wide(&a.0, &b.0));
        }
        if N >= 8 {
            return self.columns(|sum, from, to| sum.add(&a.0[from..to], &b.0[from..to]));
        }
        self.rows(a, b)
    }
    /// The same in place.
    #[inline(always)]
    fn become_product(&self, a: &mut Num<N>, b: &Num<N>) {
        if Num::<N>::HAS_CHAINS && four::is_quick() {
            let mut wide = wide(&a.0, &b.0);
            let top = self.lower_fours(&mut wide);
            return a.set_reduced(&Num(wide[1]), top, &self.m);
        }
        *a = self.mul(*a, *b);
    }
    #[inline(always)]
    fn become_square(&self, a: &mut Num<N>) {
        if Num::<N>::HAS_CHAINS && four::is_quick() {
            let mut wide = wide_square(&a.0);
            let top = self.lower_fours(&mut wide);
            return a.set_reduced(&Num(wide[1]), top, &self.m);
        }
        *a = self.square(*a);
    }
    fn rows(&self, a: Num<N>, b: Num<N>) -> Num<N> {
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
            let q = t[0].wrapping_mul(self.factor[0]);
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
        if Num::<N>::HAS_CHAINS && four::is_quick() {
            let mut out = a;
            self.become_square(&mut out);
            return out;
        }
        if let (Kind::P256, Ok(a)) = (self.kind, a.0[..].try_into()) {
            return Num::of(four::square_p256(a));
        }
        if self.has_fours() {
            return self.lowered(wide_square(&a.0));
        }
        self.squared_columns(a)
    }
    fn squared_columns(&self, a: Num<N>) -> Num<N> {
        self.columns(|sum, from, to| {
            // The products of two different limbs count twice.
            let count = to - from;
            let mut own = Sum::default();
            own.add(&a.0[from..from + count / 2], &a.0[to - count / 2..to]);
            sum.twice(own);
            if count % 2 == 1 {
                let middle = a.0[from + count / 2];
                sum.add(&[middle], &[middle]);
            }
        })
    }
    /// A Montgomery product, one column of its limbs after the other: `add` has the products of a
    /// column, which are those of the limbs from one to another with the same limbs in reverse.
    /// The multiples of m that clear the lower half go along. A column waits for no carry of the
    /// one before until its end, which a processor with several multipliers makes use of.
    fn columns(&self, add: impl Fn(&mut Sum, usize, usize)) -> Num<N> {
        let mut sum = Sum::default();
        let mut quotient = [0; N];
        for i in 0..N {
            add(&mut sum, 0, i + 1);
            sum.add(&quotient[..i], &self.m.0[1..=i]);
            quotient[i] = (sum.low as u64).wrapping_mul(self.factor[0]);
            sum.add(&[quotient[i]], &[self.m.0[0]]);
            sum.next();
        }
        let mut out = [0; N];
        for i in 0..N {
            if i + 1 < N {
                add(&mut sum, i + 1, N);
                sum.add(&quotient[i + 1..], &self.m.0[i + 1..]);
            }
            out[i] = sum.next();
        }
        Num(out).reduce(sum.low as u64, self.m)
    }
    /// A product divided by R.
    #[inline(always)]
    fn lowered(&self, wide: [[u64; N]; 2]) -> Num<N> {
        if let (Ok(m), Ok(t)) = (self.m.0[..].try_into(), wide.as_flattened().try_into()) {
            return Num::of(match self.kind {
                Kind::P256 => four::lowered_p256(t),
                _ => four::lowered(t, m, self.factor[0]),
            });
        }
        match self.kind {
            Kind::P521 => self.lowered_p521(&wide),
            _ => match (self.kind, wide.as_flattened().try_into()) {
                (Kind::P384, Ok(t)) => Num::of(four::lowered_p384(t)),
                _ => self.lowered_fours(wide),
            },
        }
    }
    fn lowered_fours(&self, mut wide: [[u64; N]; 2]) -> Num<N> {
        let top = self.lower_fours(&mut wide);
        Num(wide[1]).reduce(top, self.m)
    }
    /// Four limbs at a time, as `mul` does it with one at a time. The upper half and a carry above
    /// it are left.
    #[inline(always)]
    fn lower_fours(&self, wide: &mut [[u64; N]; 2]) -> u64 {
        let all = wide.as_flattened_mut();
        if let Some(top) = products::clear_eights(all, &self.m.0, self.factor[0]) {
            return top;
        }
        let mut top = 0;
        for i in (0..N / 4 * 4).step_by(4) {
            let (low, _) = all[i..].split_first_chunk().expect("there are four");
            let quotient = four::low_product(low, &self.factor);
            top = add_rows(&mut all[i..i + N + 4], &self.m.0, &quotient, top);
        }
        for i in N / 4 * 4..N {
            let quotient = all[i].wrapping_mul(self.factor[0]);
            let (row, above) = all[i..].split_at_mut(N);
            let carry = add_product(row, &self.m.0, quotient);
            top = add_to(&mut above[..1], &[carry], top);
        }
        top
    }
    /// For the modulus 2^521 - 1, where 2^521 counts as one. R is 2^576 and so 2^55, and a
    /// division by that turns the 521 bits around.
    fn lowered_p521(&self, wide: &[[u64; N]; 2]) -> Num<N> {
        let all = wide.as_flattened();
        // The bits from 521 on go to those below. The sum is below 2^522 for a product of two
        // numbers below the modulus, and the modulus goes away once.
        let upper = Num(std::array::from_fn(|i| {
            all[N - 1 + i] >> 9 | all.get(N + i).map_or(0, |next| next << 55)
        }));
        let mut lower = Num(wide[0]);
        lower.0[N - 1] &= 0x1ff;
        let sum = lower.add_mod(upper, self.m);
        let next = |i: usize| sum.0.get(i + 1).map_or(0, |next| next << 9);
        let mut out: [u64; N] = std::array::from_fn(|i| sum.0[i] >> 55 | next(i));
        // The lowest 55 bits come on top, from bit 466 on, which is 7 * 64 + 18.
        let low = sum.0[0] << 9 >> 9;
        out[N - 2] |= low << 18;
        out[N - 1] |= low >> 46;
        Num(out)
    }
    pub fn twice(&self, a: Num<N>) -> Num<N> {
        self.add(a, a)
    }
    /// Half of a number, modulo the modulus.
    pub fn half(&self, a: Num<N>) -> Num<N> {
        let odd = opaque((a.0[0] & 1).wrapping_neg());
        let mut own = a.0;
        let carry = add_to(&mut own, &self.m.0.map(|limb| limb & odd), 0);
        Num(own).halved(carry)
    }
    pub fn triple(&self, a: Num<N>) -> Num<N> {
        self.add(self.twice(a), a)
    }

    pub fn negative(&self, a: Num<N>) -> Num<N> {
        self.sub(Num::ZERO, a)
    }
    /// A power whose exponent is public.
    pub fn power(&self, a: Num<N>, exponent: Num<N>) -> Num<N> {
        self.powers([(a, exponent)])
    }
    /// The product of some of them.
    pub fn powers<const M: usize>(&self, sides: [(Num<N>, Num<N>); M]) -> Num<N> {
        let sides = sides.map(|(a, exponent)| {
            // The number to the powers 1, 3, 5, and so on up to 31.
            let mut odd = [a; 16];
            let square = self.square(a);
            for i in 1..16 {
                odd[i] = self.mul(odd[i - 1], square);
            }
            (odd, runs(exponent))
        });
        let mut r = None;
        for i in (0..64 * N).rev() {
            r = r.map(|r| self.square(r));
            for (odd, digits) in &sides {
                if digits[i] != 0 {
                    let own = odd[usize::from(digits[i] / 2)];
                    r = Some(r.map_or(own, |r| self.mul(r, own)));
                }
            }
        }
        r.unwrap_or(self.one())
    }
    /// A number to the powers 0 to 31.
    fn first_powers(&self, a: Num<N>) -> [Num<N>; 32] {
        let mut powers = [self.one(); 32];
        powers[1] = a;
        for i in 1..16 {
            powers[2 * i] = self.square(powers[i]);
            powers[2 * i + 1] = self.mul(powers[2 * i], a);
        }
        powers
    }
    /// A power whose exponent is public and small, but above zero.
    pub fn small_power(&self, a: Num<N>, exponent: u64) -> Num<N> {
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
        let powers = self.first_powers(a);
        let mut r = self.one();
        loop {
            // Five bits at a time, or what is left. How many there are is public.
            let (mut digit, mut count) = (0, 0);
            for bit in exponent.by_ref().take(5) {
                digit = digit << 1 | bit;
                count += 1;
            }
            if count == 0 {
                return r;
            }
            for _ in 0..count {
                self.become_square(&mut r);
            }
            // Every entry is read, so that no address tells which one it is.
            let mut power = Num::<N>::ZERO;
            for (i, other) in (0..).zip(&powers) {
                let is_it = mask(same(digit, i));
                power.0.iter_mut().zip(other.0).for_each(|(to, own)| *to |= own & is_it);
            }
            self.become_product(&mut r, &power);
        }
    }
    /// The inverse of a public number that is not zero, for a prime modulus. Both are ordinary
    /// numbers. It halves and subtracts, as the greatest common divisor is found with bits alone.
    pub fn public_inverse(&self, a: Num<N>) -> Num<N> {
        // Each number of a pair is `a` times the second one of it, modulo the modulus.
        let (mut u, mut v) = ((a, Num::ONE), (self.m, Num::ZERO));
        while u.0 != Num::ZERO {
            for own in [&mut u, &mut v] {
                while own.0 .0[0] & 1 == 0 {
                    own.0 = own.0.halved(0);
                    own.1 = self.half(own.1);
                }
            }
            let (less, is_below) = u.0.sub(v.0);
            if is_below == 0 {
                u = (less, self.sub(u.1, v.1));
            } else {
                v = (v.0.sub(u.0).0, self.sub(v.1, u.1));
            }
        }
        v.1
    }
    /// The inverse, for a prime modulus.
    pub fn inverse(&self, a: Num<N>) -> Num<N> {
        if (4..=9).contains(&N) {
            // The second R takes the place of the one that `a` has, and the inverse has not.
            return self.in_steps(a, self.encoder());
        }
        self.power(a, self.m.sub(Num::ONE).0.sub(Num::ONE).0)
    }
    /// `factor` times the inverse of the number `a`, without a branch or an address that depends on
    /// them, in the steps of Bernstein and Yang ("Fast constant-time gcd computation and modular
    /// inversion", 2019). A step divides g by two after it made that even with f, and 62 of them
    /// look at the lowest bits alone. Numbers have a sign here, and limbs of 62 bits.
    fn in_steps(&self, a: Num<N>, factor: Num<N>) -> Num<N> {
        let m = Signed::from(self.m);
        let (mut f, mut g) = (m, Signed::from(a));
        // f is d times a divided by the factor, modulo the modulus, and so is g with e.
        let (mut d, mut e) = (Signed([0; 10]), Signed::from(factor));
        let mut delta = 1;
        // As many steps as their theorem 11.2 has for numbers of this size.
        let rounds = (49 * 64 * N + 57).div_ceil(17).div_ceil(62);
        for _ in 0..rounds {
            let turn = Turn::of(&mut delta, f.0[0] as u64, g.0[0] as u64);
            (f, g) = turn.apply::<N>(&f, &g, |_| 0, &m);
            // A multiple of the modulus clears the 62 bits that go away. It adds at most half of
            // the modulus to either number.
            let clear = |low: u64| (low.wrapping_mul(self.factor[0]) << 2) as i64 >> 2;
            (d, e) = turn.apply::<N>(&d, &e, clear, &m);
        }
        // g is zero, and f is 1 or -1. d has its sign, and is at most 14 times the modulus.
        let sign = opaque((f.0[Signed::limbs::<N>() - 1] >> 63) as u64) as i64;
        d.0.iter_mut().for_each(|limb| *limb = (*limb ^ sign).wrapping_sub(sign));
        let mut sum = d.plus::<N>(&m, 16);
        for times in [16, 8, 4, 2, 1] {
            let less = sum.plus::<N>(&m, -times);
            let below = opaque((less.0[Signed::limbs::<N>() - 1] >> 63) as u64) as i64;
            sum.0.iter_mut().zip(less.0).for_each(|(own, less)| *own ^= (*own ^ less) & !below);
        }
        sum.number()
    }
    /// A number of any size modulo this one, in constant time for its size.
    pub fn whole(&self, bytes: impl IntoIterator<Item = u8>) -> Num<N> {
        let mut k = Num::ZERO;
        if self.m.0[0] & 1 == 1 {
            // As many bytes as a number has go in at once. Half of these products take the R out
            // that the others put in.
            let mut bytes: Vec<u8> = bytes.into_iter().collect();
            let square = self.encode(self.one());
            for part in bytes.rchunks(8 * N).rev() {
                let part = self.decode(self.mul(square, Num::read(part)));
                k = self.add(self.mul(square, k), part);
            }
            bu_sys::wipe(&mut bytes);
            return k;
        }
        for byte in bytes {
            for i in (0..8).rev() {
                k = self.add(k, k);
                k = k.select(self.add(k, Num::ONE), u64::from(byte >> i & 1));
            }
        }
        k
    }
}

/// A number with a sign. All limbs but the highest have 62 bits and none. There is room for five
/// bits more than `N` words have.
#[derive(Clone, Copy)]
struct Signed([i64; 10]);

const LIMB: u64 = (1 << 62) - 1;

impl Signed {
    const fn limbs<const N: usize>() -> usize {
        (64 * N + 6).div_ceil(62)
    }
    fn from<const N: usize>(x: Num<N>) -> Self {
        Self(std::array::from_fn(|i| {
            let (word, bit) = (62 * i / 64, 62 * i % 64);
            let limb = |at: usize| u128::from(x.0.get(at).copied().unwrap_or(0));
            ((limb(word) | limb(word + 1) << 64) >> bit) as i64 & LIMB as i64
        }))
    }
    /// The words of one that is not below zero and fits them.
    fn number<const N: usize>(self) -> Num<N> {
        Num(std::array::from_fn(|i| {
            let (at, bit) = (64 * i / 62, 64 * i % 62);
            let limb = |at: usize| u128::from(self.0.get(at).copied().unwrap_or(0) as u64);
            ((limb(at) | limb(at + 1) << 62 | limb(at + 2) << 124) >> bit) as u64
        }))
    }
    /// The sum with a few times another one.
    #[inline(always)]
    fn plus<const N: usize>(&self, other: &Self, times: i64) -> Self {
        let (mut out, mut carry) = (Self([0; 10]), 0i64);
        for i in 0..Self::limbs::<N>() {
            // The limbs have room for a small multiple if that goes along in 128 bits.
            let sum = i128::from(other.0[i])
                .wrapping_mul(times.into())
                .wrapping_add(self.0[i].into())
                .wrapping_add(carry.into());
            out.0[i] = sum as i64 & LIMB as i64;
            carry = (sum >> 62) as i64;
        }
        out.0[Self::limbs::<N>() - 1] |= carry << 62;
        out
    }
}

/// What 62 steps do to two numbers: these products, divided by 2^62.
struct Turn([i64; 4]);

impl Turn {
    #[inline(always)]
    fn of(delta: &mut i64, mut f: u64, mut g: u64) -> Self {
        let (mut u, mut v, mut q, mut r) = (1u64, 0u64, 0u64, 1u64);
        for _ in 0..62 {
            // Both are all ones or zero: whether g is odd, and whether f takes its place as well.
            let odd = opaque((g & 1).wrapping_neg());
            let swap = odd & (delta.wrapping_neg() >> 63) as u64;
            // g has f added to it, or taken from it if they change places. What was g is the sum
            // of f and that.
            let signed = |x: u64| (x ^ swap).wrapping_sub(swap) & odd;
            g = g.wrapping_add(signed(f));
            q = q.wrapping_add(signed(u));
            r = r.wrapping_add(signed(v));
            f = f.wrapping_add(g & swap);
            u = u.wrapping_add(q & swap) << 1;
            v = v.wrapping_add(r & swap) << 1;
            g >>= 1;
            *delta = (*delta ^ swap as i64).wrapping_sub(swap as i64).wrapping_add(1);
        }
        Self([u, v, q, r].map(|x| x as i64))
    }
    /// The two sums. `clear` has the multiple of the modulus for each, from its lowest bits.
    #[inline(always)]
    fn apply<const N: usize>(
        &self,
        a: &Signed,
        b: &Signed,
        clear: impl Fn(u64) -> i64,
        m: &Signed,
    ) -> (Signed, Signed) {
        let product = |x: i64, y: i64| i128::from(x).wrapping_mul(i128::from(y));
        let one = |u: i64, v: i64| {
            let sum = |i: usize| product(u, a.0[i]).wrapping_add(product(v, b.0[i]));
            let first = sum(0);
            let times = clear(first as u64);
            let (mut out, last) = (Signed([0; 10]), Signed::limbs::<N>() - 1);
            let mut carry = first.wrapping_add(product(times, m.0[0])) >> 62;
            for i in 1..=last {
                carry = carry.wrapping_add(sum(i)).wrapping_add(product(times, m.0[i]));
                out.0[i - 1] = carry as i64 & LIMB as i64;
                carry >>= 62;
            }
            out.0[last] = carry as i64;
            out
        };
        let Self([u, v, q, r]) = *self;
        (one(u, v), one(q, r))
    }
}

/// The same number, of which the compiler does not know anything.
#[inline(always)]
fn opaque(x: u64) -> u64 {
    if cfg!(any(target_arch = "aarch64", target_arch = "x86_64")) {
        return x.settled();
    }
    std::hint::black_box(x)
}

/// All ones for a one, and zero for a zero. It is opaque, so that the compiler cannot turn a
/// selection back into a branch on a secret number or a carry.
#[inline(always)]
pub fn mask(bit: u64) -> u64 {
    opaque(bit.wrapping_neg())
}

/// The digits of a public number, the lowest first, one for each bit. Each is zero or odd and up to
/// 31, and four zeros or more follow every other one.
fn runs<const N: usize>(k: Num<N>) -> Vec<u8> {
    let mut out = vec![0; 64 * N];
    let mut i = 0;
    while i < 64 * N {
        let above = k.0.get(i / 64 + 1).map_or(0, |limb| *limb);
        let both = u128::from(above) << 64 | u128::from(k.0[i / 64]);
        let own = (both >> (i % 64)) as u8 & 31;
        if own & 1 == 1 {
            out[i] = own;
            i += 4;
        }
        i += 1;
    }
    out
}

/// The digits of a public number, the lowest first, one for each bit and one
/// more. Each is zero or odd and from -15 to 15, and four zeros or more follow
/// every other one.
pub fn digits<const N: usize>(k: Num<N>) -> Vec<i8> {
    let bit = |i: usize| {
        k.0.get(i / 64)
            .map_or(0, |limb| (limb >> (i % 64) & 1) as i8)
    };
    let mut out = vec![0; 64 * N + 1];
    let (mut i, mut carry) = (0, 0);
    while i <= 64 * N {
        if (bit(i) + carry) & 1 == 0 {
            // A one and a carry leave the carry as it is.
            i += 1;
            continue;
        }
        let sum = (0..5).fold(carry, |sum, j| sum + (bit(i + j) << j));
        carry = i8::from(sum > 16);
        out[i] = sum - 32 * carry;
        i += 5;
    }
    out
}

/// One if the numbers are the same, or else zero, without a branch.
pub fn same(a: u64, b: u64) -> u64 {
    let differs = a ^ b;
    1 ^ (differs | differs.wrapping_neg()) >> 63
}

/// What the products of a column add up to, below 2^192.
#[derive(Default)]
struct Sum {
    low: u128,
    high: u64,
}
impl Sum {
    /// Add the products of limbs, the first with the last one.
    #[inline(always)]
    fn add(&mut self, a: &[u64], b: &[u64]) {
        let ((fours, rest), (start, others)) = (a.as_chunks::<4>(), b.as_rchunks::<4>());
        for ([a0, a1, a2, a3], [b0, b1, b2, b3]) in fours.iter().zip(others.iter().rev()) {
            self.one(*a0, *b3);
            self.one(*a1, *b2);
            self.one(*a2, *b1);
            self.one(*a3, *b0);
        }
        for (a, b) in rest.iter().zip(start.iter().rev()) {
            self.one(*a, *b);
        }
    }
    #[inline(always)]
    fn one(&mut self, a: u64, b: u64) {
        let (low, over) = self.low.overflowing_add(u128::from(a) * u128::from(b));
        self.low = low;
        self.high = self.high.wrapping_add(over.into());
    }
    /// Add another sum twice.
    #[inline(always)]
    fn twice(&mut self, other: Self) {
        let (low, over) = self.low.overflowing_add(other.low << 1);
        self.low = low;
        let high = other.high << 1 | (other.low >> 127) as u64;
        self.high = self.high.wrapping_add(high).wrapping_add(over.into());
    }
    /// The lowest limb. The others go down by one.
    #[inline(always)]
    fn next(&mut self) -> u64 {
        let out = self.low as u64;
        self.low = self.low >> 64 | u128::from(self.high) << 64;
        self.high = 0;
        out
    }
}

/// (2^64-1)^2 + 2(2^64-1) fits exactly. Explicit wrapping operations keep overflow checks out of
/// the secret path.
fn mac(a: u64, b: u64, c: u64, carry: u128) -> u128 {
    (u128::from(a) * u128::from(b))
        .wrapping_add(u128::from(c))
        .wrapping_add(carry)
}

/// The multiple of m that clears the lowest four limbs, or as many as there are. The factor is
/// -1/m modulo 2^64. It is for a constant.
const fn cleared(mut low: [u64; 4], m: &[u64], factor: u64) -> [u64; 4] {
    let mut quotient = [0; 4];
    let mut k = 0;
    while k < 4 {
        quotient[k] = low[k].wrapping_mul(factor);
        let (mut j, mut carry) = (k, 0);
        while j < 4 && j - k < m.len() {
            let sum = quotient[k] as u128 * m[j - k] as u128 + low[j] as u128 + carry;
            low[j] = sum as u64;
            carry = sum >> 64;
            j += 1;
        }
        k += 1;
    }
    quotient
}
/// Add a number and a carry, and return the carry.
#[inline(always)]
fn add_to(to: &mut [u64], from: &[u64], mut carry: u64) -> u64 {
    for (to, from) in to.iter_mut().zip(from) {
        let (sum, one) = to.overflowing_add(*from);
        let (sum, two) = sum.overflowing_add(carry);
        *to = sum;
        carry = u64::from(one | two);
    }
    carry
}
/// Add b times m to a number with as many limbs as b, and return the limb above.
#[inline(always)]
fn add_product(to: &mut [u64], b: &[u64], m: u64) -> u64 {
    to.iter_mut().zip(b).fold(0, |carry, (to, b)| {
        let sum = mac(*b, m, *to, carry);
        *to = sum as u64;
        sum >> 64
    }) as u64
}
/// The two halves of a * b + c, the lower one first.
pub fn product<const N: usize>(a: Num<N>, b: Num<N>, c: Num<N>) -> (Num<N>, Num<N>) {
    let [mut low, mut high] = wide(&a.0, &b.0);
    let carry = add_to(&mut low, &c.0, 0);
    add_to(&mut high, &[0; N], carry);
    (Num(low), Num(high))
}
/// a * b, the lower half first.
#[inline(always)]
fn wide<const N: usize>(a: &[u64; N], b: &[u64; N]) -> [[u64; N]; 2] {
    let mut out = [[0; N]; 2];
    let all = out.as_flattened_mut();
    if let (Ok(a), Ok(b)) = (a[..].try_into(), b[..].try_into()) {
        all.copy_from_slice(&four::product(a, b));
        return out;
    }
    if products::in_eights(all, a, b) {
        return out;
    }
    let (fours, rest) = b.as_chunks::<4>();
    for (i, m) in (0..).step_by(4).zip(fours) {
        add_rows(&mut all[i..i + N + 4], a, m, 0);
    }
    for (i, m) in (N - rest.len()..).zip(rest) {
        let (row, above) = all[i..].split_at_mut(N);
        above[0] = add_product(row, a, *m);
    }
    out
}
/// The same for a square.
#[inline(always)]
fn wide_square<const N: usize>(a: &[u64; N]) -> [[u64; N]; 2] {
    let mut out = [[0; N]; 2];
    let all = out.as_flattened_mut();
    if let Ok(a) = a[..].try_into() {
        all.copy_from_slice(&four::square(a));
        return out;
    }
    products::square(all, a);
    out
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

#[test]
fn ways_to_multiply_agree() {
    fn agree<const N: usize>(modulus: Option<Num<N>>) {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut limb = |i: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            // Limbs of nothing but ones or zeros carry the furthest.
            match state >> 61 {
                0 => 0,
                1 | 2 => u64::MAX,
                _ => state.rotate_left(i as u32),
            }
        };
        for _ in 0..200 {
            let mut m: [u64; N] = std::array::from_fn(&mut limb);
            m[0] |= 1;
            m[N - 1] |= 1 << 63;
            let f = Field::new(modulus.unwrap_or(Num(m)));
            let below = f.m.0[N - 1].leading_zeros();
            let [a, b] = [(); 2].map(|()| {
                let mut own: [u64; N] = std::array::from_fn(&mut limb);
                own[N - 1] = own[N - 1] << below >> below;
                Num(own).reduce(0, f.m)
            });
            let product = f.columns(|sum, from, to| sum.add(&a.0[from..to], &b.0[from..to]));
            let square = f.squared_columns(a);
            assert!(f.mul(a, b) == product && f.square(a) == square);
            assert!(f.rows(a, b) == product);
            assert!(f.lowered(wide(&a.0, &b.0)) == product);
            assert!(f.lowered(wide_square(&a.0)) == square);
            assert!(f.lowered_fours(wide(&a.0, &b.0)) == product);
            assert!(f.decode(f.encode(a)) == a);
            let sum = a.add_mod(b, f.m);
            assert!(f.add(a, b) == sum && f.sub(sum, b) == a);
            assert!(f.mul(a, f.encoder()) == f.encode(a));
            if modulus.is_some() {
                // That is a prime, so a power is the inverse too.
                let less = |x: Num<N>, by| x.sub(Num::<N>(std::array::from_fn(|i| by * u64::from(i == 0)))).0;
                let exponent = less(f.m, 2);
                for own in [a, Num::ONE, less(f.m, 1), Num::ZERO, f.one()] {
                    assert!(f.inverse(own) == f.power(own, exponent));
                }
            }
        }
    }
    let ones = |bits: u32| u64::MAX >> (64 - bits);
    agree::<4>(None);
    agree::<4>(Some(Num([u64::MAX, ones(32), 0, 0xffff_ffff_0000_0001])));
    agree::<6>(None);
    let p384 = [ones(32), !ones(32), u64::MAX - 1, u64::MAX, u64::MAX, u64::MAX];
    agree::<6>(Some(Num(p384)));
    agree::<7>(None);
    agree::<8>(None);
    agree::<9>(None);
    // The orders of P-256 and of brainpoolP512r1, and the modulus of curve448.
    agree::<4>(Some(Num::hex("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551")));
    agree::<8>(Some(Num::hex(concat!(
        "aadd9db8dbe9c48b3fd4e6ae33c9fc07cb308db3b3c9d20ed6639cca70330870",
        "553e5c414ca92619418661197fac10471db1d381085ddaddb58796829ca90069"
    ))));
    agree::<7>(Some(Num(std::array::from_fn(|i| u64::MAX - (u64::from(i == 3) << 32)))));
    agree::<9>(Some(Num(std::array::from_fn(|i| ones(if i < 8 { 64 } else { 9 })))));
    agree::<16>(None);
    agree::<24>(None);
    agree::<32>(None);
}
