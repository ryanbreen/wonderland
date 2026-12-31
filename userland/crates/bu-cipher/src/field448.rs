//! Numbers modulo p = 2^448 - 2^224 - 1, the field of X448 and Ed448 (RFC 7748 section 4.2), in
//! constant time.
//!
//! With t = 2^224, t² is t + 1. So the product of a + bt and c + dt is
//!
//! ```text
//! ac + bd + ((a + b)(c + d) - ac) t
//! ```
//!
//! which takes three products of halves instead of four (Hamburg, "Ed448-Goldilocks, a new elliptic
//! curve", section 3.2).
use super::num::Num;

/// The bits of a limb.
const BITS: usize = 56;
const MASK: u64 = (1 << BITS) - 1;

/// A number of eight limbs, the lowest first. Each limb is below 2^56 + 2^9, so that a sum of two
/// can wait for its carries, and there are other numbers for the same one modulo p.
#[derive(Clone, Copy)]
pub struct Element([u64; 8]);

/// The arithmetic, with the names that `Field` has.
pub struct Field448;

type Half = [u64; 4];
/// The sums below cannot overflow. They wrap, to have no branch for that.
fn sum<const N: usize>(terms: [u128; N]) -> u128 {
    terms.into_iter().fold(0, u128::wrapping_add)
}
fn product(a: u64, b: u64) -> u128 {
    u128::from(a) * u128::from(b)
}
/// The columns of a product of halves.
#[inline(always)]
fn columns(a: &Half, b: &Half) -> [u128; 7] {
    let m = |i: usize, j: usize| product(a[i], b[j]);
    [
        m(0, 0),
        sum([m(0, 1), m(1, 0)]),
        sum([m(0, 2), m(1, 1), m(2, 0)]),
        sum([m(0, 3), m(1, 2), m(2, 1), m(3, 0)]),
        sum([m(1, 3), m(2, 2), m(3, 1)]),
        sum([m(2, 3), m(3, 2)]),
        m(3, 3),
    ]
}
/// The same for a square.
#[inline(always)]
fn squares(a: &Half) -> [u128; 7] {
    let twice = a.map(|limb| limb << 1);
    let m = |i: usize, j: usize| product(twice[i], a[j]);
    let own = |i: usize| product(a[i], a[i]);
    [
        own(0),
        m(0, 1),
        sum([m(0, 2), own(1)]),
        sum([m(0, 3), m(1, 2)]),
        sum([m(1, 3), own(2)]),
        m(2, 3),
        own(3),
    ]
}

impl Element {
    pub const ZERO: Self = Self([0; 8]);
    pub const ONE: Self = Self([1, 0, 0, 0, 0, 0, 0, 0]);

    /// What passes the end of a limb goes to the next one, and what passes the last one to those
    /// of 1 and of t. The limbs can have 64 bits.
    #[inline(always)]
    fn carried(l: [u64; 8]) -> Self {
        let above = l.map(|limb| limb >> BITS);
        Self(std::array::from_fn(|i| {
            let across = if i == 4 { above[7] } else { 0 };
            (l[i] & MASK) + above[(i + 7) % 8] + across
        }))
    }
    /// From the columns of the three products: of the lower halves, of the upper ones, and of the
    /// sums of both. No limb of a sum is above 2^57 + 2^10, so a column is below 2^117, and what
    /// passes a limb below 2^61.
    #[inline(always)]
    fn of(low: [u128; 7], high: [u128; 7], both: [u128; 7]) -> Self {
        let at = |own: &[u128; 7], i: usize| own.get(i).map_or(0, |column| *column);
        let own: [u128; 8] = std::array::from_fn(|i| {
            // What is above t in a product of halves counts for 1 and t once more. The sums have
            // the lower product in them, so no difference is below zero.
            let k = i % 4;
            let less = |i: usize| at(&both, i).wrapping_sub(at(&low, i));
            match i < 4 {
                true => sum([low[k], high[k], less(k + 4)]),
                false => sum([less(k), at(&both, k + 4), at(&high, k + 4)]),
            }
        });
        let above = own.map(|column| (column >> BITS) as u64);
        Self::carried(std::array::from_fn(|i| {
            let across = if i == 4 { above[7] } else { 0 };
            (own[i] as u64 & MASK) + above[(i + 7) % 8] + across
        }))
    }
    #[inline(always)]
    fn halves(&self) -> [Half; 3] {
        let [a0, a1, a2, a3, b0, b1, b2, b3] = self.0;
        let both = [a0 + b0, a1 + b1, a2 + b2, a3 + b3];
        [[a0, a1, a2, a3], [b0, b1, b2, b3], both]
    }
    /// A constant.
    pub const fn hex(text: &str) -> Self {
        Self::read(Num::hex(text))
    }
    const fn read(x: Num<7>) -> Self {
        let mut out = [0; 8];
        let mut i = 0;
        while i < 8 {
            let (at, shift) = (BITS * i / 64, BITS * i % 64);
            let mut limb = x.0[at] >> shift;
            if shift > 8 && at < 6 {
                limb |= x.0[at + 1] << (64 - shift);
            }
            out[i] = limb & MASK;
            i += 1;
        }
        Self(out)
    }
    pub fn select(self, other: Self, bit: u64) -> Self {
        let [a, b] = [self, other].map(|own| Num(own.0));
        Self(a.select(b, bit).0)
    }
    pub fn wipe(&mut self) {
        bu_sys::wipe(&mut self.0);
    }
}

impl Field448 {
    pub fn one(&self) -> Element {
        Element::ONE
    }
    /// A number that may be p or above.
    pub fn encode(&self, x: Num<7>) -> Element {
        Element::read(x)
    }
    /// The number itself, below p.
    pub fn decode(&self, x: Element) -> Num<7> {
        // It is below 2p, so p goes away once or not at all: once, if adding 2^448 - p passes the
        // end.
        let pass = |mut l: [u64; 8], own: u64| {
            l[0] += own;
            l[4] += own;
            let mut carry = 0;
            for limb in &mut l {
                let sum = *limb + carry;
                *limb = sum & MASK;
                carry = sum >> BITS;
            }
            (l, carry)
        };
        let (_, passes) = pass(x.0, 1);
        let (l, _) = pass(x.0, passes);
        Num(std::array::from_fn(|i| {
            l[i] >> (8 * i) | l[i + 1] << (56 - 8 * i)
        }))
    }
    pub fn is_zero(&self, x: Element) -> bool {
        self.decode(x) == Num::ZERO
    }
    #[inline(always)]
    pub fn add(&self, a: Element, b: Element) -> Element {
        Element::carried(std::array::from_fn(|i| a.0[i] + b.0[i]))
    }
    #[inline(always)]
    pub fn sub(&self, a: Element, b: Element) -> Element {
        // 2p goes in first, whose limbs are all above those of an element.
        let twice = |i| 2 * MASK - if i == 4 { 2 } else { 0 };
        Element::carried(std::array::from_fn(|i| a.0[i] + twice(i) - b.0[i]))
    }
    pub fn twice(&self, a: Element) -> Element {
        self.add(a, a)
    }
    pub fn negative(&self, a: Element) -> Element {
        self.sub(Element::ZERO, a)
    }
    #[inline]
    pub fn mul(&self, a: Element, b: Element) -> Element {
        let ([a, b, both], [c, d, other]) = (a.halves(), b.halves());
        Element::of(columns(&a, &c), columns(&b, &d), columns(&both, &other))
    }
    #[inline]
    pub fn square(&self, a: Element) -> Element {
        let [a, b, both] = a.halves();
        Element::of(squares(&a), squares(&b), squares(&both))
    }
    fn squared(&self, a: Element, times: usize) -> Element {
        (0..times).fold(a, |own, _| self.square(own))
    }
    /// The power by (p - 3) / 4, which is 223 ones, a zero, and 222 ones.
    pub fn root_power(&self, a: Element) -> Element {
        // The power by some ones, from those by fewer.
        let joined = |high, low, count| self.mul(self.squared(high, count), low);
        let two = joined(a, a, 1);
        let three = joined(two, a, 1);
        let nine = joined(joined(three, three, 3), three, 3);
        let eighteen = joined(nine, nine, 9);
        let all37 = joined(joined(eighteen, eighteen, 18), a, 1);
        let all111 = joined(joined(all37, all37, 37), all37, 37);
        let all222 = joined(all111, all111, 111);
        joined(joined(all222, a, 1), all222, 223)
    }
    pub fn inverse(&self, a: Element) -> Element {
        // p - 2 is four times that number, and one.
        self.mul(self.squared(self.root_power(a), 2), a)
    }
}

/// Against the arithmetic that serves every modulus.
#[test]
fn agrees_with_the_other_field() {
    let p = "fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    let (f, slow) = (Field448, super::num::Field::<7>::new(Num::hex(p)));
    let p = slow.m;
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut limb = |_: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        [state, u64::MAX, 0][(state >> 60) as usize % 3]
    };
    let least = |x: Num<7>| x.reduce(0, p);
    for own in [Num::ZERO, Num::ONE, p, p.sub(Num::ONE).0, Num([u64::MAX; 7])] {
        assert!(f.decode(f.encode(own)) == least(own));
        assert!(f.decode(f.negative(f.encode(own))) == slow.negative(least(own)));
    }
    for _ in 0..2000 {
        let [a, b] = [(); 2].map(|()| Num(std::array::from_fn(&mut limb)));
        // As large as the limbs of an element get.
        let [mut x, mut y] = [a, b].map(|own| f.encode(own));
        let [mut a, mut b] = [a, b].map(|own| slow.encode(least(own)));
        for _ in 0..3 {
            let own = f.decode(f.mul(x, y));
            assert!(own == slow.decode(slow.mul(a, b)));
            assert!(f.decode(f.square(x)) == slow.decode(slow.square(a)));
            (x, y) = (f.sub(x, y), f.add(x, y));
            (a, b) = (slow.sub(a, b), slow.add(a, b));
        }
        // The largest limbs that there can be.
        let full = Element([(1 << BITS) + (1 << 9) - 1; 8]);
        let same = slow.encode(f.decode(full));
        assert!(f.decode(f.mul(full, x)) == slow.decode(slow.mul(same, a)));
        assert!(f.decode(f.square(full)) == slow.decode(slow.square(same)));
        assert!(f.decode(f.sub(x, full)) == slow.decode(slow.sub(a, same)));
    }
    let own = f.encode(Num([7; 7]));
    assert!(f.decode(f.mul(f.inverse(own), own)) == Num::ONE);
}
