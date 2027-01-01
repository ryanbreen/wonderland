//! Ed25519 (RFC 8032 section 5.1). The field is that of X25519. The time does not depend on the
//! private key, or on a number that comes from it: no branch and no address does.
use super::{
    num::{Field as Order, Num},
    x25519::{Element, Field, ONE, ZERO},
};
use std::sync::OnceLock;

/// The order of the base point.
static ORDER: Order<4> = Order::new(Num::hex(
    "1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed",
));
/// The number d of the curve -x² + y² = 1 + dx²y².
const D: Field = Field([
    929955233495203,
    466365720129213,
    1662059464998953,
    2033849074728123,
    1442794654840575,
]);
/// The same twice, and the root of -1, which is 2^((p-1)/4).
const TWICE_D: Field = Field([
    1859910466990425,
    932731440258426,
    1072319116312658,
    1815898335770999,
    633789495995903,
]);
const ROOT: Field = Field([
    1718705420411056,
    234908883556509,
    2233514472574048,
    2117202627021982,
    765476049583133,
]);
/// The base point (section 5.1).
const BASE: [u8; 32] = {
    let mut own = [0x66; 32];
    own[0] = 0x58;
    own
};

/// X/Z and Y/Z, and T with XY = ZT. All of them are close.
#[derive(Clone, Copy)]
struct Point {
    x: Field,
    y: Field,
    z: Field,
    t: Field,
}
/// What an addition takes of a point whose Z is one: y + x, y - x, and 2dxy, all of them close.
#[derive(Clone, Copy)]
struct Ready([Field; 3]);

const NOTHING: Point = Point {
    x: ZERO,
    y: ONE,
    z: ONE,
    t: ZERO,
};

impl Point {
    /// The formulas of section 5.1.4, for points whose T may be missing.
    fn double(&self) -> Self {
        let (a, b) = (self.x.squared(), self.y.squared());
        let zz = self.z.squared();
        let h = a.plus(&b);
        let e = h.minus(&self.x.plus(&self.y).squared());
        let g = a.minus(&b);
        let f = zz.plus(&zz).plus(&g);
        Self::of(&e, &f, &g, &h)
    }
    /// The end of each of the formulas. The four are wide.
    #[inline(always)]
    fn of(e: &Field, f: &Field, g: &Field, h: &Field) -> Self {
        Self {
            x: e.times(f),
            y: g.times(h),
            z: f.times(g),
            t: e.times(h),
        }
    }
    /// The sum with any point, which can be the same one: the law is complete.
    #[inline(always)]
    fn add(&self, other: &Ready) -> Self {
        let [plus, minus, t] = &other.0;
        let a = self.y.minus(&self.x).times(minus);
        let b = self.y.plus(&self.x).times(plus);
        let c = self.t.times(t);
        let d = self.z.plus(&self.z);
        Self::of(&b.minus(&a), &d.minus(&c), &d.plus(&c), &b.plus(&a))
    }
    fn negative(&self) -> Self {
        let [x, t] = [self.x, self.t].map(|own| ZERO.minus(&own).times(&ONE));
        Self { x, t, ..*self }
    }
    /// The point of public bytes (section 5.1.3).
    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut raw: [u8; 32] = bytes.try_into().ok()?;
        let sign = raw[31] >> 7;
        raw[31] &= 127;
        let y = Field::decode(&raw);
        if y.encode() != raw {
            return None;
        }
        let square = y.squared();
        let top = square.minus(&ONE).times(&ONE);
        let bottom = square.times(&D).plus(&ONE).times(&ONE);
        // The square root of top / bottom, if it has one, without an inverse.
        let cube = bottom.squared().times(&bottom);
        let part = top.times(&cube);
        let mut x = part.times(&part.times(&cube).times(&bottom).root_power());
        let seen = x.squared().times(&bottom).encode();
        if seen == ZERO.minus(&top).times(&ONE).encode() {
            x = x.times(&ROOT);
        } else if seen != top.encode() {
            return None;
        }
        let own = x.encode();
        if sign == 1 && own == [0; 32] {
            return None;
        }
        if own[0] & 1 != sign {
            x = ZERO.minus(&x).times(&ONE);
        }
        let t = x.times(&y);
        Some(Self { x, y, z: ONE, t })
    }
    /// The bytes of a point, with the inverse of its Z.
    fn encode(&self, inverse: &Field) -> [u8; 32] {
        let mut out = self.y.times(inverse).encode();
        out[31] |= (self.x.times(inverse).encode()[0] & 1) << 7;
        out
    }
    fn wipe(&mut self) {
        for own in [&mut self.x, &mut self.y, &mut self.z, &mut self.t] {
            bu_sys::wipe(&mut own.0);
        }
    }
}
impl Ready {
    /// The same for many points at once, with one inverse for all of them (Montgomery).
    fn of(points: &[Point]) -> Vec<Self> {
        let mut before = Vec::with_capacity(points.len());
        let mut all = ONE;
        for own in points {
            before.push(all);
            all = all.times(&own.z);
        }
        let mut inverse = all.inverse();
        let mut out = Vec::with_capacity(points.len());
        for (own, before) in points.iter().zip(&before).rev() {
            let z = inverse.times(before);
            inverse = inverse.times(&own.z);
            let (x, y) = (own.x.times(&z), own.y.times(&z));
            out.push(Self([
                y.plus(&x).times(&ONE),
                y.minus(&x).times(&ONE),
                x.times(&y).times(&TWICE_D),
            ]));
        }
        out.reverse();
        out
    }
    fn negative(&self) -> Self {
        let [plus, minus, t] = self.0;
        Self([minus, plus, ZERO.minus(&t).times(&ONE)])
    }
}

/// The base point times 1 to 8, then 256 times as much, and so on.
fn multiples() -> &'static [[Ready; 8]] {
    static ALL: OnceLock<Vec<[Ready; 8]>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut points = Vec::with_capacity(256);
        let mut base = Point::decode(&BASE).unwrap_or(NOTHING);
        for _ in 0..32 {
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
/// The base point as often as a secret number below 2^255 says.
fn generated(scalar: &[u8; 32]) -> Point {
    // Its digits from -8 to 8 in base 16.
    let mut digits = [0i8; 64];
    let mut carry = 0;
    for (i, digit) in digits.iter_mut().enumerate() {
        let own = (scalar[i / 2] >> (4 * (i % 2)) & 15) as i8 + carry;
        carry = if i < 63 { (own + 8) >> 4 } else { 0 };
        *digit = own - (carry << 4);
    }
    let multiples = multiples();
    let mut acc = NOTHING;
    for odd in [1, 0] {
        if odd == 0 {
            acc = (0..4).fold(acc, |acc, _| acc.double());
        }
        for (own, row) in digits[odd..].iter().step_by(2).zip(multiples) {
            acc = acc.add(&chosen(row, *own));
        }
    }
    bu_sys::wipe(&mut digits);
    acc
}
/// A point of a row, as a digit says. All of them are read, so that no address tells which one it
/// is.
#[inline(always)]
fn chosen(row: &[Ready; 8], digit: i8) -> Ready {
    let minus = std::hint::black_box((digit >> 7) as i64 as u64);
    let size = u64::from(digit.unsigned_abs());
    let mut out = [ONE.0, ONE.0, ZERO.0];
    for (j, own) in (1..).zip(row) {
        let mask = std::hint::black_box(super::num::same(size, j).wrapping_neg());
        for (out, own) in out.iter_mut().zip(&own.0) {
            for (out, own) in out.iter_mut().zip(own.0) {
                *out ^= (*out ^ own) & mask;
            }
        }
    }
    let [mut plus, mut less, mut t] = out;
    for (a, b) in plus.iter_mut().zip(&mut less) {
        let change = (*a ^ *b) & minus;
        *a ^= change;
        *b ^= change;
    }
    let other = ZERO.minus(&Field(t)).times(&ONE).0;
    for (t, other) in t.iter_mut().zip(other) {
        *t ^= (*t ^ other) & minus;
    }
    Ready([Field(plus), Field(less), Field(t)])
}

/// The digits of a public number below 2^253: each is zero or odd and from -15 to 15, and four
/// zeros or more follow every other one.
fn sparse(scalar: &[u8; 32]) -> [i8; 256] {
    let bit = |i: usize| scalar.get(i / 8).map_or(0, |own| (own >> (i % 8) & 1) as i8);
    let mut out = [0; 256];
    let (mut i, mut carry) = (0, 0);
    while i < 256 {
        if (bit(i) + carry) & 1 == 0 {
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
/// `u` times the base point and `v` times another, all of which is public.
fn both(u: &[u8; 32], v: &[u8; 32], point: &Point) -> Point {
    static ODD: OnceLock<Vec<Ready>> = OnceLock::new();
    // A point times 1, 3, 5, and so on up to 15.
    let odd = |point: &Point| {
        let twice = Ready::of(&[point.double()])[0];
        let next = |own: &Point| Some(own.add(&twice));
        let all: Vec<Point> = std::iter::successors(Some(*point), next).take(8).collect();
        Ready::of(&all)
    };
    let base = ODD.get_or_init(|| odd(&Point::decode(&BASE).unwrap_or(NOTHING)));
    let own = odd(point);
    let sides = [(base, sparse(u)), (&own, sparse(v))];
    let mut acc = NOTHING;
    for i in (0..256).rev() {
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

/// A number of the order, the lowest byte first.
fn bytes(x: Num<4>) -> [u8; 32] {
    let mut out = [0; 32];
    x.write(&mut out);
    out.reverse();
    out
}
/// A hash as a number, whose first byte is the lowest.
fn number(hash: &[u8]) -> Num<4> {
    ORDER.whole(hash.iter().rev().copied())
}
fn hash(parts: &[&[u8]]) -> Vec<u8> {
    let mut all = super::joined(parts);
    let hash = super::hash(512, &all);
    // Each hash but that of a check has a secret in it.
    bu_sys::wipe(&mut all);
    hash
}

/// Whether the signature is one of this key (section 5.1.7).
pub fn verify(key: &[u8], message: &[u8], signature: &[u8]) -> Option<()> {
    let (r, s) = signature.split_at_checked(32)?;
    let mut s: [u8; 32] = s.try_into().ok()?;
    let scalar = s;
    s.reverse();
    if Num::<4>::read(&s).sub(ORDER.m).1 == 0 {
        return None;
    }
    let point = Point::decode(key)?;
    // With a key whose order divides the cofactor, anyone can sign.
    let small = point.double().double().double();
    if small.x.encode() == [0; 32] && small.y.encode() == small.z.encode() {
        return None;
    }
    let k = bytes(number(&hash(&[r, key, message])));
    let sum = both(&scalar, &k, &point.negative());
    (sum.encode(&sum.z.inverse()) == r).then_some(())
}
/// The number behind a private key, and what its nonces come from (section 5.1.5).
fn secret(seed: &[u8]) -> ([u8; 32], Vec<u8>) {
    let mut low = hash(&[seed]);
    let prefix = low.split_off(32);
    let mut scalar = std::array::from_fn(|i| low[i]);
    bu_sys::wipe(&mut low);
    scalar[0] &= 248;
    scalar[31] = scalar[31] & 127 | 64;
    (scalar, prefix)
}
pub fn public(seed: &[u8]) -> Vec<u8> {
    let (mut scalar, mut prefix) = secret(seed);
    let mut point = generated(&scalar);
    let mut inverse = point.z.inverse();
    let out = point.encode(&inverse).to_vec();
    bu_sys::wipe(&mut scalar);
    bu_sys::wipe(&mut prefix);
    bu_sys::wipe(&mut inverse.0);
    point.wipe();
    out
}
/// Section 5.1.6. The public key is computed with it, since a signature with the wrong one would
/// give the private key away.
pub fn sign(seed: &[u8], message: &[u8]) -> Vec<u8> {
    let (mut scalar, mut prefix) = secret(seed);
    let mut sum = hash(&[&prefix, message]);
    let mut nonce = number(&sum);
    let mut nonce_bytes = bytes(nonce);
    let mut points = [&scalar, &nonce_bytes].map(generated);
    // One inverse serves both: that of the product.
    let mut all = points[0].z.times(&points[1].z).inverse();
    let mut inverses = [1, 0].map(|other: usize| all.times(&points[other].z));
    let [key, r] = [0, 1].map(|i| points[i].encode(&inverses[i]));
    let k = number(&hash(&[&r, &key, message]));
    let mut own = number(&scalar);
    let s = ORDER.add(nonce, ORDER.mul(ORDER.encode(k), own));
    for own in [&mut scalar, &mut nonce_bytes] {
        bu_sys::wipe(own);
    }
    for own in [&mut sum, &mut prefix] {
        bu_sys::wipe(own);
    }
    for own in [&mut nonce, &mut own] {
        bu_sys::wipe(&mut own.0);
    }
    for own in points.iter_mut() {
        own.wipe();
    }
    for own in inverses.iter_mut().chain([&mut all]) {
        bu_sys::wipe(&mut own.0);
    }
    [r, bytes(s)].concat()
}

#[test]
fn constants_and_tables() {
    let text = |hex: &str| {
        let mut own: [u8; 32] = super::bytes(hex).try_into().unwrap();
        own.reverse();
        Field::decode(&own)
    };
    // -121665/121666, twice that, and a root of -1.
    let small = |n| Field([n, 0, 0, 0, 0]);
    let d = ZERO.minus(&small(121_665)).times(&small(121_666).inverse());
    assert_eq!(d.encode(), D.encode());
    assert_eq!(d.plus(&d).times(&ONE).encode(), TWICE_D.encode());
    let minus = ZERO.minus(&ONE).times(&ONE).encode();
    assert_eq!(ROOT.squared().encode(), minus);
    let base = Point::decode(&BASE).unwrap();
    let x = "216936d3cd6e53fec0a4e231fdd6dc5c692cc7609525a7b2c9562d608f25d51a";
    assert_eq!(base.x.encode(), text(x).encode());
    // The two ways to multiply agree, also where every digit has a carry.
    let shown = |own: Point| own.encode(&own.z.inverse());
    let mut scalar = [0x88; 32];
    for step in 0..40u8 {
        scalar[31] &= 15;
        let two = shown(both(&scalar, &[0; 32], &base));
        assert_eq!(shown(generated(&scalar)), two);
        assert_eq!(shown(both(&[0; 32], &scalar, &base)), two);
        for (i, own) in scalar.iter_mut().enumerate() {
            *own = own.wrapping_mul(29).wrapping_add(i as u8 ^ step);
        }
    }
    // The largest secret, whose highest digit is 8, is eight less than 2^255.
    let mut most = [255; 32];
    (most[0], most[31]) = (248, 127);
    let mut large = ORDER.whole(most.iter().rev().copied());
    assert_eq!(shown(generated(&most)), shown(both(&bytes(large), &[0; 32], &base)));
    large = ORDER.sub(Num::ZERO, large);
    let minus = both(&bytes(large), &[0; 32], &base).negative();
    assert_eq!(shown(generated(&most)), shown(minus));
}
