//! Ed448 (RFC 8032 section 5.2), without a context. The time does not depend on the private key, or
//! on a number that comes from it: no branch and no address does.
use super::{
    field448::{Element, Field448},
    num::{same, Field, Num},
};
use bu_hash::Shake;
use std::sync::OnceLock;

const FIELD: Field448 = Field448;
/// The modulus.
const MODULUS: Num<7> = Num::hex(
    "fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
);
/// The order of the base point.
static ORDER: Field<7> = Field::new(Num::hex(
    "3fffffffffffffffffffffffffffffffffffffffffffffffffffffff7cca23e9c44edb49aed63690216cc2728dc58f552378c292ab5844f3",
));
/// The number d of the curve x² + y² = 1 + dx²y², which is -39081.
const D: Element = Element::hex(
    "fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffff6756",
);
/// The base point.
const BASE: [Element; 2] = [
    Element::hex(
        "4f1970c66bed0ded221d15a622bf36da9e146570470f1767ea6de324a3d3a46412ae1af72ab66511433b80e18b00938e2626a82bc70cc05e",
    ),
    Element::hex(
        "693f46716eb6bc248876203756c9c7624bea73736ca3984087789c1e05a0c2d73ad3ff1ce67c39c4fdbd132c4ed7c8ad9808795bf230fa14",
    ),
];
/// The bytes of a point: a coordinate, and one bit of the other.
const SIZE: usize = 57;

/// X/Z and Y/Z, and T with XY = ZT.
#[derive(Clone, Copy)]
struct Point([Element; 4]);
/// What an addition takes of a point whose Z is one: x, y, x + y, and dxy.
#[derive(Clone, Copy)]
struct Ready([Element; 4]);

impl Point {
    fn nothing() -> Self {
        Self([Element::ZERO, FIELD.one(), FIELD.one(), Element::ZERO])
    }
    fn affine(x: Element, y: Element) -> Self {
        Self([x, y, FIELD.one(), FIELD.mul(x, y)])
    }
    /// The complete law of Hisil, Wong, Carter, and Dawson, "Twisted Edwards Curves Revisited",
    /// section 3.1. It holds for each two points, as d is no square.
    #[inline(never)]
    fn add(&self, other: &Ready) -> Self {
        let f = FIELD;
        let ([x1, y1, z1, t1], [x2, y2, sum, t2]) = (self.0, other.0);
        let (a, b, c) = (f.mul(x1, x2), f.mul(y1, y2), f.mul(t1, t2));
        let e = f.sub(f.sub(f.mul(f.add(x1, y1), sum), a), b);
        Self::of(e, f.sub(z1, c), f.add(z1, c), f.sub(b, a))
    }
    fn of(e: Element, f: Element, g: Element, h: Element) -> Self {
        let own = FIELD;
        Self([own.mul(e, f), own.mul(g, h), own.mul(f, g), own.mul(e, h)])
    }
    /// Section 3.3 there.
    #[inline(never)]
    fn double(&self) -> Self {
        let f = FIELD;
        let [x, y, z, _] = self.0;
        let (a, b) = (f.square(x), f.square(y));
        let g = f.add(a, b);
        let e = f.sub(f.square(f.add(x, y)), g);
        Self::of(e, f.sub(g, f.twice(f.square(z))), g, f.sub(a, b))
    }
    fn negative(&self) -> Self {
        let [x, y, z, t] = self.0;
        Self([FIELD.negative(x), y, z, FIELD.negative(t)])
    }
    fn encode(&self, inverse: Element) -> Vec<u8> {
        let f = FIELD;
        let [x, y] = [0, 1].map(|i| f.decode(f.mul(self.0[i], inverse)));
        let mut out = bytes(y);
        out[SIZE - 1] = (x.0[0] as u8 & 1) << 7;
        out
    }
    /// The point of public bytes (section 5.2.3).
    fn decode(bytes: &[u8]) -> Option<Self> {
        let f = FIELD;
        let (last, raw) = bytes.split_last()?;
        let sign = last >> 7;
        if bytes.len() != SIZE || last & 127 != 0 {
            return None;
        }
        let raw: Vec<u8> = raw.iter().rev().copied().collect();
        let y = Num::read(&raw);
        if y.sub(MODULUS).1 == 0 {
            return None;
        }
        let y = f.encode(y);
        let square = f.square(y);
        // x² (1 - d y²) = 1 - y². With u and v for the two sides, the root of u/v is
        // u³ v (u⁵ v³)^((p-3)/4), if there is one.
        let u = f.sub(f.one(), square);
        let v = f.sub(f.one(), f.mul(D, square));
        let uv = f.mul(u, v);
        let front = f.mul(f.square(u), uv);
        let mut x = f.mul(front, f.root_power(f.mul(front, f.square(uv))));
        if !f.is_zero(f.sub(f.mul(v, f.square(x)), u)) || f.is_zero(x) && sign == 1 {
            return None;
        }
        if f.decode(x).0[0] as u8 & 1 != sign {
            x = f.negative(x);
        }
        Some(Self::affine(x, y))
    }
    fn wipe(&mut self) {
        self.0.iter_mut().for_each(Element::wipe);
    }
}
impl Ready {
    /// The same for many points at once, with one inverse for all of them (Montgomery).
    fn of(points: &[Point]) -> Vec<Self> {
        let f = FIELD;
        let mut before = Vec::with_capacity(points.len());
        let mut all = f.one();
        for own in points {
            before.push(all);
            all = f.mul(all, own.0[2]);
        }
        let mut inverse = f.inverse(all);
        let mut out = Vec::with_capacity(points.len());
        for (Point([x, y, z, _]), before) in points.iter().zip(&before).rev() {
            let own = f.mul(inverse, *before);
            inverse = f.mul(inverse, *z);
            let (x, y) = (f.mul(*x, own), f.mul(*y, own));
            out.push(Self([x, y, f.add(x, y), f.mul(D, f.mul(x, y))]));
        }
        out.reverse();
        out
    }
    fn negative(&self) -> Self {
        let f = FIELD;
        let [x, y, _, t] = self.0;
        Self([f.negative(x), y, f.sub(y, x), f.negative(t)])
    }
    fn select(&self, other: &Self, bit: u64) -> Self {
        Self(std::array::from_fn(|i| self.0[i].select(other.0[i], bit)))
    }
}

/// The base point times 1 to 8, then 256 times as much, and so on.
fn multiples() -> &'static [[Ready; 8]] {
    static ALL: OnceLock<Vec<[Ready; 8]>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut points = Vec::with_capacity(SIZE * 8);
        let mut base = Point::affine(BASE[0], BASE[1]);
        for _ in 0..SIZE {
            let own = Ready::of(&[base])[0];
            let mut next = base;
            for _ in 0..8 {
                points.push(next);
                next = next.add(&own);
            }
            for _ in 0..8 {
                base = base.double();
            }
        }
        let all = Ready::of(&points);
        all.as_chunks::<8>().0.to_vec()
    })
}
/// The base point as often as a secret number says.
fn generated(scalar: Num<7>) -> Point {
    // Its digits from -8 to 8 in base 16, and what they carry on.
    let mut digits = [0i8; 2 * SIZE];
    let mut carry = 0;
    for (i, digit) in digits.iter_mut().enumerate() {
        let limb = scalar.0.get(i / 16).map_or(0, |own| *own);
        let own = (limb >> (4 * (i % 16)) & 15) as i8 + carry;
        carry = (own + 8) >> 4;
        *digit = own - (carry << 4);
    }
    let multiples = multiples();
    let mut acc = Point::nothing();
    for odd in [1, 0] {
        if odd == 0 {
            acc = (0..4).fold(acc, |acc, _| acc.double());
        }
        for (digit, row) in digits[odd..].iter().step_by(2).zip(multiples) {
            // Every entry is read, so that no address tells which one it is.
            let size = u64::from(digit.unsigned_abs());
            let one = FIELD.one();
            let mut own = Ready([Element::ZERO, one, one, Element::ZERO]);
            for (j, other) in (1..).zip(row) {
                own = own.select(other, same(size, j));
            }
            let minus = (digit >> 7) as u64 & 1;
            acc = acc.add(&own.select(&own.negative(), minus));
        }
    }
    bu_sys::wipe(&mut digits);
    acc
}
/// `u` times the base point and `v` times another, all of which is public.
fn both(u: Num<7>, v: Num<7>, point: &Point) -> Point {
    let sides = [(Point::affine(BASE[0], BASE[1]), u), (*point, v)].map(|(point, k)| {
        // The point times 1, 3, 5, and so on up to 15.
        let twice = Ready::of(&[point.double()])[0];
        let next = |own: &Point| Some(own.add(&twice));
        let odd: Vec<Point> = std::iter::successors(Some(point), next).take(8).collect();
        (Ready::of(&odd), super::num::digits(k))
    });
    let mut acc = Point::nothing();
    for i in (0..=448).rev() {
        acc = acc.double();
        for (odd, digits) in &sides {
            let digit = digits[i];
            if digit != 0 {
                let own = &odd[usize::from(digit.unsigned_abs() / 2)];
                acc = match digit < 0 {
                    true => acc.add(&own.negative()),
                    false => acc.add(own),
                };
            }
        }
    }
    acc
}

/// The bytes of a number, the lowest first.
fn bytes(x: Num<7>) -> Vec<u8> {
    let mut out: Vec<u8> = x.0.into_iter().flat_map(u64::to_le_bytes).collect();
    out.push(0);
    out
}
/// A hash as a number, whose first byte is the lowest.
fn number(hash: &[u8]) -> Num<7> {
    ORDER.whole(hash.iter().rev().copied())
}
/// Section 5.2: the name, no hash of the message, and no context. The first hash of a private key
/// has none of them.
fn hash(parts: &[&[u8]], private: bool) -> Vec<u8> {
    let front: &[u8] = if private { b"" } else { b"SigEd448\0\0" };
    let mut own = Shake::of(256, front);
    parts.iter().for_each(|part| own.update(part));
    let mut out = vec![0; 2 * SIZE];
    own.read(&mut out);
    out
}

/// Whether the signature is one of this key (section 5.2.7).
pub fn verify(key: &[u8], message: &[u8], signature: &[u8]) -> Option<()> {
    let (r, s) = signature.split_at_checked(SIZE)?;
    let (last, s) = s.split_last()?;
    let s: Vec<u8> = s.iter().rev().copied().collect();
    let scalar = Num::read(&s);
    if s.len() + 1 != SIZE || *last != 0 || scalar.sub(ORDER.m).1 == 0 {
        return None;
    }
    let point = Point::decode(key)?;
    // With a key whose order divides the cofactor, anyone can sign.
    let small = point.double().double();
    if FIELD.is_zero(small.0[0]) && FIELD.is_zero(FIELD.sub(small.0[1], small.0[2])) {
        return None;
    }
    let k = number(&hash(&[r, key, message], false));
    let sum = both(scalar, k, &point.negative());
    (sum.encode(FIELD.inverse(sum.0[2])) == r).then_some(())
}
/// The number behind a private key, and what its nonces come from (section 5.2.5).
fn secret(seed: &[u8]) -> (Num<7>, Vec<u8>) {
    let mut low = hash(&[seed], true);
    let prefix = low.split_off(SIZE);
    low.truncate(SIZE - 1);
    low.reverse();
    let mut scalar = Num::read(&low);
    bu_sys::wipe(&mut low);
    scalar.0[0] &= !3;
    scalar.0[6] |= 1 << 63;
    (scalar, prefix)
}
pub fn public(seed: &[u8]) -> Vec<u8> {
    let (mut scalar, mut prefix) = secret(seed);
    let mut point = generated(scalar);
    let mut inverse = FIELD.inverse(point.0[2]);
    let out = point.encode(inverse);
    bu_sys::wipe(&mut scalar.0);
    bu_sys::wipe(&mut prefix);
    inverse.wipe();
    point.wipe();
    out
}
/// Section 5.2.6. The public key is computed with it, since a signature with the wrong one would
/// give the private key away.
pub fn sign(seed: &[u8], message: &[u8]) -> Vec<u8> {
    let f = FIELD;
    let (mut scalar, mut prefix) = secret(seed);
    let mut sum = hash(&[&prefix, message], false);
    let mut nonce = number(&sum);
    let mut points = [scalar, nonce].map(generated);
    // One inverse serves both: that of the product.
    let mut all = f.inverse(f.mul(points[0].0[2], points[1].0[2]));
    let mut inverses = [1, 0].map(|other: usize| f.mul(all, points[other].0[2]));
    let [key, r] = [0, 1].map(|i| points[i].encode(inverses[i]));
    let k = number(&hash(&[&r, &key, message], false));
    // The scalar can be above the order, which it is reduced by first.
    let mut whole = bytes(scalar);
    let mut own = number(&whole);
    let s = ORDER.add(nonce, ORDER.mul(ORDER.encode(k), own));
    for own in [&mut sum, &mut prefix, &mut whole] {
        bu_sys::wipe(own);
    }
    for own in [&mut scalar, &mut nonce, &mut own] {
        bu_sys::wipe(&mut own.0);
    }
    inverses.iter_mut().chain([&mut all]).for_each(Element::wipe);
    points.iter_mut().for_each(Point::wipe);
    [r, bytes(s)].concat()
}

#[test]
fn two_ways_to_multiply_agree() {
    let base = Point::affine(BASE[0], BASE[1]);
    let shown = |own: Point| own.encode(FIELD.inverse(own.0[2]));
    let mut scalar = Num([0x8888_8888_8888_8888; 7]);
    for step in 0..30 {
        // The second number is too large for the first way only where it is above the order.
        let two = shown(both(scalar, Num::ZERO, &base));
        assert_eq!(shown(generated(scalar)), two);
        assert_eq!(shown(both(Num::ZERO, scalar, &base)), two);
        for (i, own) in scalar.0.iter_mut().enumerate() {
            *own = own.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (i + step) as u64;
        }
        if step == 1 {
            scalar = Num([u64::MAX; 7]);
        }
    }
}
