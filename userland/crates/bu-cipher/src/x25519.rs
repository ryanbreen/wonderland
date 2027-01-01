//! X25519, written from RFC 7748 and its errata.
//!
//! No branch, index, or early exit depends on the private key or on a value
//! that comes from it. What a loop counts, and which bit it takes, is public.
//! The build's overflow checks are branches as well, but by the bounds below no
//! input can make one of them fire.
//!
//! The numbers of the ladder have limbs of 51 bits, or of 64 where the processor keeps the carries
//! of two sums at once (`four`).
#[cfg(target_arch = "x86_64")]
use bu_sys::folded::Number;
#[cfg(test)]
mod tests;

/// The bits of a limb.
const BITS: u32 = 51;
const MASK: u64 = (1 << BITS) - 1;

/// An integer modulo p = 2^255 - 19. The limbs l0 to l4 stand for
///
/// ```text
/// l0 + 2^51 l1 + 2^102 l2 + 2^153 l3 + 2^204 l4
/// ```
///
/// A limb may be larger than 51 bits, so that sums can wait for their carries.
/// Each function says what it takes and what it gives, in these terms:
///
/// - a *close* number has limbs below 2^51 + 2^25;
/// - a *wide* number has limbs below 2^54.
///
/// The limb after l4 would stand for 2^255, which is 19 modulo p. So what
/// passes the top comes back at the bottom, times 19.
#[derive(Clone, Copy)]
pub(super) struct Field(pub(super) [u64; 5]);

pub(super) const ZERO: Field = Field([0; 5]);
pub(super) const ONE: Field = Field([1, 0, 0, 0, 0]);

fn product(a: u64, b: u64) -> u128 {
    u128::from(a) * u128::from(b)
}

impl Field {
    /// The decoding of section 5, which ignores the highest bit. The numbers
    /// from p to 2^255 - 1 need no care here: they are close like the others,
    /// and only `encode` has to know the least form of a number.
    pub(super) fn decode(bytes: &[u8; 32]) -> Self {
        let mut words = [0; 4];
        for (word, chunk) in words.iter_mut().zip(bytes.chunks_exact(8)) {
            *word = chunk.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b));
        }
        let [a, b, c, d] = words;
        // The limbs start at the bits 0, 51, 102 = 64 + 38, 153 = 128 + 25,
        // and 204 = 192 + 12. The last one ends at bit 254.
        Self([
            a & MASK,
            (a >> 51 | b << 13) & MASK,
            (b >> 38 | c << 26) & MASK,
            (c >> 25 | d << 39) & MASK,
            d >> 12 & MASK,
        ])
    }

    /// The least form of a close number, as section 5 encodes it.
    pub(super) fn encode(self) -> [u8; 32] {
        let mut l = self.0;
        // The number n is below 2^255 + 2^230, and so below 2p. The least form
        // is n - qp, where q is 1 if n >= p, and 0 otherwise. As n >= p means
        // n + 19 >= 2^255, q is the carry out of the top limb of n + 19. Each
        // sum here is below 2^52.
        let q = l.iter().fold(19, |carry, limb| (limb + carry) >> BITS);
        // n - qp is n + 19q - 2^255 q, and the last part is the carry out of
        // the top limb, which is dropped.
        let mut carry = 19 * q;
        for limb in &mut l {
            let sum = *limb + carry;
            *limb = sum & MASK;
            carry = sum >> BITS;
        }
        // The limbs have 51 bits each now, so the parts of a word do not
        // overlap, and the highest bit of the last word is 0.
        let words = [
            l[0] | l[1] << 51,
            l[1] >> 13 | l[2] << 38,
            l[2] >> 26 | l[3] << 25,
            l[3] >> 39 | l[4] << 12,
        ];
        let mut out = [0; 32];
        for (chunk, word) in out.chunks_exact_mut(8).zip(words) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        out
    }

    /// The sum of two close numbers. Its limbs are below 2^52 + 2^26, so it is
    /// wide. The sum of two sums, and that of a sum and a difference, are wide too.
    #[inline(always)]
    pub(super) fn plus(&self, other: &Self) -> Self {
        let (a, b) = (&self.0, &other.0);
        Self(std::array::from_fn(|i| a[i] + b[i]))
    }

    /// The difference of two close numbers. It has 2p added, whose limbs can be
    /// written as 2^52 - 38 and four times 2^52 - 2. Each is more than the limb
    /// of a close number, so nothing goes below 0. The limbs of the result are
    /// below 2^51 + 2^25 + 2^52 < 2^53, so it is wide. It is wide too if the first
    /// is the sum of two close numbers.
    #[inline(always)]
    pub(super) fn minus(&self, other: &Self) -> Self {
        const TWICE: [u64; 5] = [2 * (MASK - 18), 2 * MASK, 2 * MASK, 2 * MASK, 2 * MASK];
        let (a, b) = (&self.0, &other.0);
        Self(std::array::from_fn(|i| a[i] + TWICE[i] - b[i]))
    }

    /// The product of two wide numbers, which is close.
    ///
    /// Column k has the products a_i b_j with i + j = k, and 19 times those
    /// with i + j = k + 5, which stand for 2^255 times as much. A factor of 19
    /// goes to b first: 19 b_j < 2^59 fits its word.
    #[inline(always)]
    pub(super) fn times(&self, other: &Self) -> Self {
        let [a0, a1, a2, a3, a4] = self.0;
        let [b0, b1, b2, b3, b4] = other.0;
        let [c1, c2, c3, c4] = [19 * b1, 19 * b2, 19 * b3, 19 * b4];
        let m = product;
        Self::settle([
            m(a0, b0) + m(a1, c4) + m(a2, c3) + m(a3, c2) + m(a4, c1),
            m(a0, b1) + m(a1, b0) + m(a2, c4) + m(a3, c3) + m(a4, c2),
            m(a0, b2) + m(a1, b1) + m(a2, b0) + m(a3, c4) + m(a4, c3),
            m(a0, b3) + m(a1, b2) + m(a2, b1) + m(a3, b0) + m(a4, c4),
            m(a0, b4) + m(a1, b3) + m(a2, b2) + m(a3, b1) + m(a4, b0),
        ])
    }

    /// The square of a wide number, which is close. The columns are those of
    /// `times`, with equal products taken once and doubled. A factor of 2 goes
    /// to one side, and one of 19 to the other: 2 a_i < 2^55, and
    /// 19 a_i < 2^59.
    #[inline(always)]
    pub(super) fn squared(&self) -> Self {
        let [a0, a1, a2, a3, a4] = self.0;
        let [d0, d1, d2, d3] = [2 * a0, 2 * a1, 2 * a2, 2 * a3];
        let [c3, c4] = [19 * a3, 19 * a4];
        let m = product;
        Self::settle([
            m(a0, a0) + m(d1, c4) + m(d2, c3),
            m(d0, a1) + m(d2, c4) + m(a3, c3),
            m(d0, a2) + m(a1, a1) + m(d3, c4),
            m(d0, a3) + m(d1, a2) + m(a4, c4),
            m(d0, a4) + m(d1, a3) + m(a2, a2),
        ])
    }

    /// The carries of a product of wide numbers. The result is close.
    ///
    /// A product of two limbs is below 2^108. Column k has k + 1 plain ones,
    /// and 4 - k that count 19 times. That makes at most 77, 59, 41, 23, and 5
    /// times 2^108.
    ///
    /// - Every column is below 77 * 2^108 before its carry comes, and below
    ///   2^115 with it. So every carry is below 2^64 and fits a word.
    /// - The carry out of column 3 is below 2^64, so column 4 is below
    ///   5 * 2^108 + 2^64, and its own carry is below 5 * 2^57 + 2^13. That
    ///   times 19 is below 96 * 2^57, and with the 51 bits of limb 0 added it
    ///   is still below 2^64.
    /// - The last carry, from limb 0 to limb 1, is therefore below 2^13. Limb 1
    ///   ends below 2^51 + 2^13, and the others below 2^51.
    #[inline(always)]
    fn settle(columns: [u128; 5]) -> Self {
        let [c0, mut c1, mut c2, mut c3, mut c4] = columns;
        let low = |column: u128| column as u64 & MASK;
        let high = |column: u128| (column >> BITS) as u64;
        c1 += u128::from(high(c0));
        c2 += u128::from(high(c1));
        c3 += u128::from(high(c2));
        c4 += u128::from(high(c3));
        let first = low(c0) + 19 * high(c4);
        Self([
            first & MASK,
            low(c1) + (first >> BITS),
            low(c2),
            low(c3),
            low(c4),
        ])
    }

    /// A small multiple of a wide number, plus a close one. The factor is below
    /// 2^17. The result is close.
    ///
    /// Each column is below 2^71 + 2^52 and the carry that comes to it. So the
    /// carries are below 2^20 + 2, and 19 times the last one is below 2^25.
    #[inline(always)]
    fn scaled(&self, factor: u64, more: &Self) -> Self {
        let mut carry = 0;
        let mut out = [0; 5];
        for ((out, limb), more) in out.iter_mut().zip(self.0).zip(more.0) {
            let column = product(limb, factor) + u128::from(more + carry);
            *out = column as u64 & MASK;
            carry = (column >> BITS) as u64;
        }
        out[0] += 19 * carry;
        Self(out)
    }
}

/// What the ladder and the powers of a number take.
pub(super) trait Element: Copy {
    /// A small number. It is of the same kind as the one that is there.
    fn small(&self, limb: u64) -> Self;
    fn encode(self) -> [u8; 32];
    fn plus(&self, other: &Self) -> Self;
    fn minus(&self, other: &Self) -> Self;
    fn times(&self, other: &Self) -> Self;
    fn squared(&self) -> Self;
    /// A small multiple, and another number.
    fn scaled(&self, factor: u64, more: &Self) -> Self;
    fn limbs(&mut self) -> &mut [u64];

    /// The square of the square, and so on, `times` times.
    fn squarings(&self, times: usize) -> Self {
        (0..times).fold(*self, |n, _| n.squared())
    }

    /// n^(p - 2), which is 1 / n, and 0 for 0. It takes and gives a close
    /// number.
    ///
    /// The exponent is 2^255 - 21 = 2^5 (2^250 - 1) + 11. If x is n^(2^i - 1)
    /// and y is n^(2^j - 1), then n^(2^(i + j) - 1) is y times x after j more
    /// squarings, which is how the run of 250 ones grows.
    fn inverse(&self) -> Self {
        let (ones250, eleven) = self.ones();
        ones250.squarings(5).times(&eleven)
    }
    /// n^((p - 5) / 8), which is n^(2^252 - 3), for a square root.
    fn root_power(&self) -> Self {
        self.ones().0.squarings(2).times(self)
    }
    /// n^(2^250 - 1) and n^11.
    fn ones(&self) -> (Self, Self) {
        let join = |x: &Self, j: usize, y: &Self| x.squarings(j).times(y);
        let two = self.squared();
        let nine = join(&two, 2, self);
        let eleven = nine.times(&two);
        // 31 = 2 * 11 + 9
        let ones5 = join(&eleven, 1, &nine);
        let ones10 = join(&ones5, 5, &ones5);
        let ones20 = join(&ones10, 10, &ones10);
        let ones40 = join(&ones20, 20, &ones20);
        let ones50 = join(&ones40, 10, &ones10);
        let ones100 = join(&ones50, 50, &ones50);
        let ones200 = join(&ones100, 100, &ones100);
        (join(&ones200, 50, &ones50), eleven)
    }
}

impl Element for Field {
    fn small(&self, limb: u64) -> Self {
        Self([limb, 0, 0, 0, 0])
    }
    fn encode(self) -> [u8; 32] {
        self.encode()
    }
    #[inline(always)]
    fn plus(&self, other: &Self) -> Self {
        self.plus(other)
    }
    #[inline(always)]
    fn minus(&self, other: &Self) -> Self {
        self.minus(other)
    }
    #[inline(always)]
    fn times(&self, other: &Self) -> Self {
        self.times(other)
    }
    #[inline(always)]
    fn squared(&self) -> Self {
        self.squared()
    }
    #[inline(always)]
    fn scaled(&self, factor: u64, more: &Self) -> Self {
        self.scaled(factor, more)
    }
    #[inline(always)]
    fn limbs(&mut self) -> &mut [u64] {
        &mut self.0
    }
}

/// The decoding of section 5 with limbs of 64 bits, where the processor is one for them.
#[cfg(target_arch = "x86_64")]
fn whole(bytes: &[u8; 32]) -> Option<Number> {
    let words = bytes.as_chunks().0;
    let mut own = std::array::from_fn(|i| u64::from_le_bytes(words[i]));
    own[3] &= u64::MAX >> 1;
    Number::new(own)
}
#[cfg(target_arch = "x86_64")]
impl Element for Number {
    fn small(&self, limb: u64) -> Self {
        self.small(limb)
    }
    fn encode(self) -> [u8; 32] {
        // 2^255 is 19. Once, that leaves a number below 2^255 + 19, and so below 2p.
        let lower = |mut own: Self| {
            let top = &mut own.limbs()[3];
            let above = *top >> 63;
            *top &= u64::MAX >> 1;
            (own, above)
        };
        let add = |own: &Self, times| own.small(times).scaled(19, own);
        let (own, above) = lower(self);
        let own = add(&own, above);
        // p goes away if the number is not below it, which 19 more bring to 2^255.
        let (_, above) = lower(add(&own, 1));
        let (mut own, _) = lower(add(&own, above));
        let mut out = [0; 32];
        for (to, limb) in out.as_chunks_mut().0.iter_mut().zip(own.limbs()) {
            *to = limb.to_le_bytes();
        }
        out
    }
    #[inline(always)]
    fn plus(&self, other: &Self) -> Self {
        self.plus(other)
    }
    #[inline(always)]
    fn minus(&self, other: &Self) -> Self {
        self.minus(other)
    }
    #[inline(always)]
    fn times(&self, other: &Self) -> Self {
        self.times(other)
    }
    #[inline(always)]
    fn squared(&self) -> Self {
        self.squared()
    }
    #[inline(always)]
    fn scaled(&self, factor: u64, more: &Self) -> Self {
        self.scaled(factor, more)
    }
    #[inline(always)]
    fn limbs(&mut self) -> &mut [u64] {
        self.limbs()
    }
}

/// Exchange two numbers if the mask is all ones, and not if it is 0.
#[inline(always)]
fn swap<E: Element>(mask: u64, a: &mut E, b: &mut E) {
    for (a, b) in a.limbs().iter_mut().zip(b.limbs()) {
        let change = mask & (*a ^ *b);
        *a ^= change;
        *b ^= change;
    }
}

/// The ladder of section 5, whose names for the values these are. `u` is the
/// close number of the point, and `by_u` multiplies a close number by it and
/// gives a close one.
#[inline(always)]
fn ladder<E: Element>(scalar: &[u8; 32], u: E, by_u: impl Fn(&E) -> E) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] = k[31] & 127 | 64;
    // These four are close before and after every step.
    let [mut x2, mut z2, mut x3, mut z3] = [u.small(1), u.small(0), u, u.small(1)];
    let mut swapped = 0;
    for t in (0..255).rev() {
        let bit = u64::from(k[t / 8] >> (t % 8) & 1);
        // Keep the mask opaque, so that the optimizer cannot make a branch of it.
        let mask = std::hint::black_box((swapped ^ bit).wrapping_neg());
        swap(mask, &mut x2, &mut x3);
        swap(mask, &mut z2, &mut z3);
        swapped = bit;

        let (a, b) = (x2.plus(&z2), x2.minus(&z2));
        let (c, d) = (x3.plus(&z3), x3.minus(&z3));
        let (aa, bb) = (a.squared(), b.squared());
        let (da, cb) = (d.times(&a), c.times(&b));
        let e = aa.minus(&bb);
        x3 = da.plus(&cb).squared();
        z3 = by_u(&da.minus(&cb).squared());
        x2 = aa.times(&bb);
        // a24 is (486662 - 2) / 4.
        z2 = e.times(&e.scaled(121_665, &aa));
    }
    // The lowest bit of k is 0, so the last step leaves nothing to exchange.
    let mut inverse = z2.inverse();
    let out = x2.times(&inverse).encode();
    bu_sys::wipe(&mut k);
    for own in [&mut x2, &mut z2, &mut x3, &mut z3, &mut inverse] {
        bu_sys::wipe(own.limbs());
    }
    out
}

/// X25519 of a private key and the other side's public key. Every 32 bytes are
/// good for either. The result is 0 for a point of small order (section 6.1),
/// which the caller has to refuse.
pub fn x25519(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32] {
    #[cfg(target_arch = "x86_64")]
    if let Some(u) = whole(point) {
        return shared(scalar, u);
    }
    shared(scalar, Field::decode(point))
}
fn shared<E: Element>(scalar: &[u8; 32], u: E) -> [u8; 32] {
    ladder(scalar, u, |n| n.times(&u))
}

/// The public key of a private key: X25519 with the base point, whose u is 9
/// (section 4.1).
pub fn x25519_basepoint(scalar: &[u8; 32]) -> [u8; 32] {
    let mut u = [0; 32];
    u[0] = 9;
    #[cfg(target_arch = "x86_64")]
    if let Some(u) = whole(&u) {
        return public(scalar, u);
    }
    public(scalar, Field::decode(&u))
}
fn public<E: Element>(scalar: &[u8; 32], u: E) -> [u8; 32] {
    ladder(scalar, u, |n| n.scaled(9, &u.small(0)))
}
