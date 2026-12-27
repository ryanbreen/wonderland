//! Fixed-width integers and Montgomery arithmetic whose timing does not depend
//! on the values. Limbs are little-endian. Curves and RSA private keys share it.
use bu_sys::Settled;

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
        let (words, borrow) = less(&self.0, &rhs.0);
        (Self(words), u64::from(borrow))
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
    /// The modulus is that of P-256, most of whose bits need no product.
    p256: bool,
}

impl<const N: usize> Field<N> {
    /// Whether products of eight limbs with eight are the quickest way. For x86-64, whose carries
    /// share two registers with the products, the columns are.
    const HAS_BLOCKS: bool = cfg!(target_arch = "aarch64") && N >= 16 && N.is_multiple_of(8);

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
            p256: N == 4
                && m.0[0] == u64::MAX
                && m.0[1] == u64::MAX >> 32
                && m.0[2] == 0
                && m.0[3] == P256_TOP,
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
        if self.p256 {
            return self.lowered(product(a, b, Num::ZERO));
        }
        if Self::HAS_BLOCKS {
            return self.lowered_blocks(wide(&a, &b));
        }
        if N >= 8 {
            return self.columns(|sum, from, to| sum.add(&a.0[from..to], &b.0[from..to]));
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
        if self.p256 {
            return self.lowered(squared(a));
        }
        if Self::HAS_BLOCKS {
            return self.lowered_blocks(wide_square(&a));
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
            quotient[i] = (sum.low as u64).wrapping_mul(self.factor);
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
    /// A product divided by R, eight limbs at a time, as `mul` does it with one at a time.
    fn lowered_blocks(&self, mut wide: [[u64; N]; 2]) -> Num<N> {
        let count = N / 8;
        let m = self.m.0.as_chunks::<8>().0;
        let all = wide.as_flattened_mut().as_chunks_mut::<8>().0;
        let mut top = 0;
        for i in 0..count {
            let (quotient, mut carry) = cleared(&all[i], &m[0], self.factor);
            for j in 1..count {
                (all[i + j], carry) = block(&quotient, &m[j], &all[i + j], &carry);
            }
            top = add_to(&mut all[i + count], &carry, top);
        }
        Num(wide[1]).reduce(top, self.m)
    }
    /// A product divided by R, for P-256. The modulus is 2^256 - 2^224 + 2^192 + 2^96 - 1,
    /// so the lowest limb is what clears itself, and its multiple takes shifts and one product.
    fn lowered(&self, (low, high): (Num<N>, Num<N>)) -> Num<N> {
        let mut t = low.0;
        let mut carry = 0;
        for next in high.0 {
            let q = t[0];
            let top = u128::from(q) * u128::from(P256_TOP);
            let add = |a: u64, b: u64, c: u64| {
                let sum = u128::from(a)
                    .wrapping_add(u128::from(b))
                    .wrapping_add(u128::from(c));
                (sum as u64, (sum >> 64) as u64)
            };
            let c;
            (t[0], c) = add(t[1], q << 32, 0);
            let (word, c) = add(t[2], q >> 32, c);
            t[1] = word;
            let (word, c) = add(t[3], top as u64, c);
            t[2] = word;
            // The upper half is below 2^64 - 1, so it takes the carry in.
            (t[3], carry) = add(next, ((top >> 64) as u64).wrapping_add(c), carry);
        }
        Num(t).reduce(carry, self.m)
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
                power = power.select(*other, same(digit, i));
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

/// Eight limbs. Their products are the same work whatever they are, with no branch but the ends of
/// loops that always go as far.
type Block = [u64; 8];
/// a * b + c + d, the lower half first. It fits exactly.
#[inline(never)]
fn block(a: &Block, b: &Block, c: &Block, d: &Block) -> (Block, Block) {
    let (mut low, mut t) = ([0; 8], *c);
    for (low, b) in low.iter_mut().zip(b) {
        (*low, t) = row(a, *b, &t);
    }
    let carry = add_to(&mut low, d, 0);
    add_to(&mut t, &[0; 8], carry);
    (low, t)
}
/// a * b + t, the lowest limb first.
#[inline(always)]
fn row(a: &Block, b: u64, t: &Block) -> (u64, Block) {
    let mut t = *t;
    let (low, b) = settled(std::array::from_fn(|i| a[i].wrapping_mul(b)), b);
    let top = add_to(&mut t, &low, 0);
    let (mut out, b) = settled([t[1], t[2], t[3], t[4], t[5], t[6], t[7], top], b);
    let high = std::array::from_fn(|i| (u128::from(a[i]) * u128::from(b) >> 64) as u64);
    let (high, _) = settled(high, b);
    add_to(&mut out, &high, 0);
    (t[0], out)
}
/// The products come first, then their sums, and then what is next. The compiler would mix them,
/// which some processors take far longer for.
#[inline(always)]
fn settled(x: Block, y: u64) -> (Block, u64) {
    let [a, b, c, d, e, f, g, h] = x;
    let [a, b, c, d, e, f, g, h, y] = [a, b, c, d, e, f, g, h, y].settled();
    ([a, b, c, d, e, f, g, h], y)
}
/// The multiple of m that clears t, and what t and it add up to above that.
#[inline(never)]
fn cleared(t: &Block, m: &Block, factor: u64) -> (Block, Block) {
    let (mut quotient, mut t) = ([0; 8], *t);
    for q in &mut quotient {
        *q = t[0].wrapping_mul(factor);
        (_, t) = row(m, *q, &t);
    }
    (quotient, t)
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
/// a * b, the lower half first.
fn wide<const N: usize>(a: &Num<N>, b: &Num<N>) -> [[u64; N]; 2] {
    let mut out = [[0; N]; 2];
    let (a, b) = (a.0.as_chunks::<8>().0, b.0.as_chunks::<8>().0);
    let all = out.as_flattened_mut().as_chunks_mut::<8>().0;
    for (i, a) in a.iter().enumerate() {
        let mut carry = [0; 8];
        for (j, b) in b.iter().enumerate() {
            (all[i + j], carry) = block(a, b, &all[i + j], &carry);
        }
        all[i + b.len()] = carry;
    }
    out
}
/// The same for a square.
fn wide_square<const N: usize>(a: &Num<N>) -> [[u64; N]; 2] {
    let mut out = [[0; N]; 2];
    let a = a.0.as_chunks::<8>().0;
    let all = out.as_flattened_mut().as_chunks_mut::<8>().0;
    // The products of two different blocks count twice.
    for i in 0..a.len() {
        let mut carry = [0; 8];
        for j in i + 1..a.len() {
            (all[i + j], carry) = block(&a[i], &a[j], &all[i + j], &carry);
        }
        all[i + a.len()] = carry;
    }
    let (mut bit, mut carry) = (0, 0);
    for (i, a) in a.iter().enumerate() {
        let (low, high) = block(a, a, &[0; 8], &[0; 8]);
        for (at, own) in [(2 * i, low), (2 * i + 1, high)] {
            for word in &mut all[at] {
                (*word, bit) = (*word << 1 | bit, *word >> 63);
            }
            carry = add_to(&mut all[at], &own, carry);
        }
    }
    out
}

/// The highest limb of the modulus of P-256.
const P256_TOP: u64 = 0xffff_ffff_0000_0001;

/// The two halves of a square, the lower one first.
fn squared<const N: usize>(a: Num<N>) -> (Num<N>, Num<N>) {
    // The products of two different limbs, once.
    let mut wide = [[0; N]; 2];
    for i in 0..N {
        let mut carry = 0u128;
        for j in i + 1..N {
            let at = &mut wide[(i + j) / N][(i + j) % N];
            let v = (u128::from(a.0[i]) * u128::from(a.0[j]))
                .wrapping_add(u128::from(*at))
                .wrapping_add(carry);
            *at = v as u64;
            carry = v >> 64;
        }
        wide[1][i] = carry as u64;
    }
    // Twice that, and the squares of the limbs.
    let (mut bit, mut carry) = (0, 0u128);
    for i in 0..N {
        let square = u128::from(a.0[i]) * u128::from(a.0[i]);
        for (k, part) in [(2 * i, square as u64), (2 * i + 1, (square >> 64) as u64)] {
            let at = &mut wide[k / N][k % N];
            let twice = *at << 1 | bit;
            bit = *at >> 63;
            let sum = u128::from(twice)
                .wrapping_add(u128::from(part))
                .wrapping_add(carry);
            *at = sum as u64;
            carry = sum >> 64;
        }
    }
    let [low, high] = wide;
    (Num(low), Num(high))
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

#[test]
fn blocks_and_columns_agree() {
    fn agree<const N: usize>() {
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
            let f = Field::new(Num(m));
            let [a, b] = [(); 2].map(|()| Num(std::array::from_fn(&mut limb)).reduce(0, f.m));
            let product = f.columns(|sum, from, to| sum.add(&a.0[from..to], &b.0[from..to]));
            assert!(f.lowered_blocks(wide(&a, &b)) == product);
            assert!(f.lowered_blocks(wide_square(&a)) == f.squared_columns(a));
        }
    }
    agree::<16>();
    agree::<24>();
    agree::<32>();
}
