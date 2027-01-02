//! Short Weierstrass curves with cofactor one (SP 800-186 and RFC 5639).
//! Field elements use Montgomery form, while wire values and scalar bits use
//! ordinary integers.
use super::{
    joined,
    num::{digits, mask, same, Field, Num},
};
use bu_sys::accounts::session::Secret as Hidden;
use std::sync::{
    atomic::{AtomicUsize, Ordering::Relaxed},
    OnceLock,
};

#[derive(Clone, Copy)]
struct Affine<const N: usize>(Num<N>, Num<N>);

// Jacobian coordinates (X/Z², Y/Z³). Z=0 represents infinity.
#[derive(Clone, Copy)]
struct Point<const N: usize>(Num<N>, Num<N>, Num<N>);

impl<const N: usize> Point<N> {
    const INFINITY: Self = Self(Num::ZERO, Num::ZERO, Num::ZERO);

    fn select(self, other: Self, bit: u64) -> Self {
        Self(
            self.0.select(other.0, bit),
            self.1.select(other.1, bit),
            self.2.select(other.2, bit),
        )
    }

    fn double(self, curve: &Curve<N>) -> Self {
        let f = &curve.field;
        let Self(x, y, z) = self;
        let zz = f.square(z);
        // The rest takes twice the coordinate alone.
        let y = f.twice(y);
        let yy = f.square(y);
        let m = match curve.a {
            None => f.triple(f.mul(f.sub(x, zz), f.add(x, zz))),
            Some(a) => f.add(f.triple(f.square(x)), f.mul(a, f.square(zz))),
        };
        let s = f.mul(x, yy);
        let u = f.sub(f.square(m), f.twice(s));
        let v = f.sub(f.mul(m, f.sub(s, u)), f.half(f.square(yy)));
        Self(u, v, f.mul(y, z))
    }

    /// The sum of any two points, which are public.
    fn plus(self, other: Self, curve: &Curve<N>) -> Self {
        if self.2 == Num::ZERO {
            return other;
        }
        if other.2 == Num::ZERO {
            return self;
        }
        match self.add(other, curve) {
            (_, 1) => self.double(curve),
            (sum, _) => sum,
        }
    }

    /// The sum of two points, and whether they are the same one. The sum is wrong then, and also
    /// when one of them is infinity.
    fn add(self, other: Self, curve: &Curve<N>) -> (Self, u64) {
        let f = &curve.field;
        let (zz, ww) = (f.square(self.2), f.square(other.2));
        let x = f.mul(self.0, ww);
        let y = f.mul(self.1, f.mul(ww, other.2));
        let dx = f.sub(f.mul(other.0, zz), x);
        let dy = f.sub(f.mul(other.1, f.mul(zz, self.2)), y);
        let hh = f.square(dx);
        let hhh = f.mul(hh, dx);
        let v = f.mul(x, hh);
        let u = f.sub(f.sub(f.square(dy), hhh), f.twice(v));
        // Opposite points give Z=0.
        let sum = Self(
            u,
            f.sub(f.mul(dy, f.sub(v, u)), f.mul(y, hhh)),
            f.mul(f.mul(self.2, other.2), dx),
        );
        (sum, dx.zero_bit() & dy.zero_bit())
    }

    /// The sum with a point that `add` would have with 1 as its third number.
    fn add_affine(self, other: Affine<N>, curve: &Curve<N>) -> Self {
        let f = &curve.field;
        let Self(x, y, z) = self;
        let zz = f.square(z);
        let dx = f.sub(f.mul(other.0, zz), x);
        let dy = f.sub(f.mul(other.1, f.mul(zz, z)), y);
        let hh = f.square(dx);
        let hhh = f.mul(hh, dx);
        let v = f.mul(x, hh);
        let u = f.sub(f.sub(f.square(dy), hhh), f.twice(v));
        Self(
            u,
            f.sub(f.mul(dy, f.sub(v, u)), f.mul(y, hhh)),
            f.mul(z, dx),
        )
    }

    fn affine(self, f: &Field<N>) -> Affine<N> {
        let iz = f.inverse(self.2);
        let iz2 = f.square(iz);
        Affine(
            f.decode(f.mul(self.0, iz2)),
            f.decode(f.mul(self.1, f.mul(iz, iz2))),
        )
    }
}

/// The numbers of the entry of a table that a secret index names, or zeros if there is none. Every
/// entry is read, so that no address tells which one it is.
fn pick<T, const N: usize, const M: usize>(
    table: &[T],
    parts: impl Fn(&T) -> [Num<N>; M],
    index: u64,
) -> [Num<N>; M] {
    let mut out = [Num::ZERO; M];
    for (i, entry) in (0..).zip(table) {
        let is_it = mask(same(index, i));
        for (to, own) in out.iter_mut().zip(parts(entry)) {
            to.0.iter_mut().zip(own.0).for_each(|(to, own)| *to |= own & is_it);
        }
    }
    out
}

pub struct Curve<const N: usize> {
    /// The bytes of a coordinate.
    pub size: usize,
    field: Field<N>,
    order: Field<N>,
    /// The first coefficient, or None for -3. This and the rest are elements of
    /// the field, so `ready` puts them into its form.
    a: Option<Num<N>>,
    b: Num<N>,
    gx: Num<N>,
    gy: Num<N>,
    /// How often a secret number of times the generator was asked for, and what makes that quicker
    /// for those who ask often.
    uses: AtomicUsize,
    multiples: OnceLock<Vec<[Affine<N>; 32]>>,
}

impl<const N: usize> Curve<N> {
    const fn ready(mut self) -> Self {
        if let Some(a) = self.a {
            self.a = Some(self.field.encoded(a));
        }
        self.b = self.field.encoded(self.b);
        self.gx = self.field.encoded(self.gx);
        self.gy = self.field.encoded(self.gy);
        self
    }

    fn generator(&self) -> Affine<N> {
        Affine(self.gx, self.gy)
    }
    /// The generator times 1 to 32, then 64 times as much, 64^2 times, and so on.
    fn multiples(&self) -> Vec<[Affine<N>; 32]> {
        let f = &self.field;
        let mut base = Point(self.gx, self.gy, f.one());
        let mut points = Vec::new();
        let rows = 8 * self.size / 6 + 1;
        for _ in 0..rows {
            let mut own = base;
            for _ in 0..32 {
                points.push(own);
                own = own.plus(base, self);
            }
            for _ in 0..6 {
                base = base.double(self);
            }
        }
        // One inversion serves all: that of the product (Montgomery).
        let mut all = f.one();
        let mut before = Vec::new();
        for Point(_, _, z) in &points {
            before.push(all);
            all = f.mul(all, *z);
        }
        let mut inverse = f.inverse(all);
        let mut out = vec![[self.generator(); 32]; rows];
        let slots = out.as_flattened_mut().iter_mut().rev();
        for ((slot, Point(x, y, z)), before) in
            slots.zip(points.iter().rev()).zip(before.iter().rev())
        {
            let own = f.mul(inverse, *before);
            inverse = f.mul(inverse, *z);
            let square = f.square(own);
            *slot = Affine(f.mul(*x, square), f.mul(*y, f.mul(own, square)));
        }
        out
    }

    // RFC 8446 §4.2.8.2. Uncompressed finite points only. Each group
    // has a prime order, so membership needs no further subgroup test.
    fn point(&self, bytes: &[u8]) -> Option<Affine<N>> {
        let xy = bytes.strip_prefix(&[4])?;
        if xy.len() != 2 * self.size {
            return None;
        }
        let f = &self.field;
        let (x, y) = xy.split_at(self.size);
        let (x, y) = (Num::read(x), Num::read(y));
        if x.sub(f.m).1 == 0 || y.sub(f.m).1 == 0 {
            return None;
        }
        let (x, y) = (f.encode(x), f.encode(y));
        (f.square(y) == self.square(x)).then_some(Affine(x, y))
    }
    /// Whether these bytes are a point of the curve, in any of the forms of SEC 1 section 2.3.3.
    fn holds(&self, bytes: &[u8]) -> bool {
        match bytes {
            [2 | 3, ..] => self.whole(bytes).is_some(),
            [4, ..] => self.point(bytes).is_some(),
            // Both coordinates, and what the last bit of the second one is.
            [sign @ (6 | 7), xy @ ..] => {
                xy.last().is_some_and(|last| last & 1 == sign & 1)
                    && self.point(&[&[4], xy].concat()).is_some()
            }
            _ => false,
        }
    }
    /// What the curve has at `x`: the square of the other coordinate, if a point is there.
    fn square(&self, x: Num<N>) -> Num<N> {
        let f = &self.field;
        let linear = match self.a {
            None => f.negative(f.triple(x)),
            Some(a) => f.mul(a, x),
        };
        f.add(f.add(f.mul(f.square(x), x), linear), self.b)
    }
    /// A public point with one coordinate as one with both (SEC 1 section 2.3.4).
    fn whole(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let (sign @ (2 | 3), raw) = bytes.split_first()? else {
            return None;
        };
        let f = &self.field;
        let x = Num::read(raw);
        if raw.len() != self.size || x.sub(f.m).1 == 0 {
            return None;
        }
        let square = self.square(f.encode(x));
        // Each modulus here is one less than a multiple of four, so this power is the root if
        // there is one.
        let quarter = f.m.0.iter().rev().scan(0, |above, own| {
            let limb = *above << 62 | own >> 2;
            *above = *own;
            Some(limb)
        });
        let mut power = Num::ZERO;
        power.0.iter_mut().rev().zip(quarter).for_each(|(to, own)| *to = own);
        let power = power.add_mod(Num::ONE, f.m);
        let root = f.power(square, power);
        if f.square(root) != square {
            return None;
        }
        let mut y = f.decode(root);
        if y.0[0] & 1 != u64::from(sign & 1) {
            // No point of a curve of odd order has a zero here.
            y = f.m.sub(y).0;
        }
        let mut out = vec![0; 8 * N];
        y.write(&mut out);
        Some([&[4], raw, &out[8 * N - self.size..]].concat())
    }

    /// `u` times the generator and `v` times a point, all of which is public.
    fn both(&self, u: Num<N>, v: Num<N>, point: Affine<N>) -> Point<N> {
        let sides = [(self.generator(), u), (point, v)].map(|(Affine(x, y), k)| {
            // The point times 1, 3, 5, and so on up to 15.
            let mut odd = [Point(x, y, self.field.one()); 8];
            let twice = odd[0].double(self);
            for i in 1..8 {
                odd[i] = odd[i - 1].plus(twice, self);
            }
            (odd, digits(k))
        });
        let mut acc = Point::INFINITY;
        for i in (0..=64 * N).rev() {
            acc = acc.double(self);
            for (odd, digits) in &sides {
                let digit = digits[i];
                if digit != 0 {
                    let Point(x, y, z) = odd[usize::from(digit.unsigned_abs() / 2)];
                    let y = if digit < 0 { self.field.negative(y) } else { y };
                    acc = acc.plus(Point(x, y, z), self);
                }
            }
        }
        acc
    }

    /// The numbers that make the curve: the field, both coefficients, the generator as a point,
    /// and the order.
    pub fn numbers(&self) -> [Vec<u8>; 5] {
        let f = &self.field;
        let bytes = |x: Num<N>| {
            let mut out = vec![0; 8 * N];
            x.write(&mut out);
            out.split_off(8 * N - self.size)
        };
        let a = self.a.unwrap_or(f.negative(f.triple(f.one())));
        let generator = [vec![4], bytes(f.decode(self.gx)), bytes(f.decode(self.gy))].concat();
        [bytes(f.m), bytes(f.decode(a)), bytes(f.decode(self.b)), generator, bytes(self.order.m)]
    }

    // FIPS 186-5 §6.4.2. All of its inputs are public.
    pub fn verify(&self, key: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> Option<()> {
        let q = self.point(key)?;
        let n = &self.order;
        let (r, s) = (self.scalar(r)?, self.scalar(s)?);
        let z = Num::read(&digest[..digest.len().min(self.size)]).reduce(0, n.m);
        let w = match N {
            ..=4 => n.inverse(n.encode(s)),
            _ => n.encode(n.public_inverse(s)),
        };
        // Multiplying ordinary z and r by Montgomery w cancels R.
        let u = n.mul(z, w);
        let v = n.mul(r, w);
        self.starts(self.both(u, v, q), r)
    }
    /// The same for SM2 (draft-shen-sm2-ecdsa-02 section 5.3), whose digest has the key as well.
    fn verify_sm2(&self, key: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> Option<()> {
        let q = self.point(key)?;
        let n = &self.order;
        let (r, s) = (self.scalar(r)?, self.scalar(s)?);
        let t = n.add(r, s);
        if t == Num::ZERO || digest.len() != self.size {
            return None;
        }
        self.starts(self.both(s, t, q), n.sub(r, Num::read(digest).reduce(0, n.m)))
    }
    /// A number of a signature, which is from 1 to n-1.
    fn scalar(&self, bytes: &[u8]) -> Option<Num<N>> {
        let x = Num::read(bytes);
        (bytes.len() <= self.size && x != Num::ZERO && x.sub(self.order.m).1 == 1).then_some(x)
    }
    /// Whether the first coordinate of a public point leaves `r` modulo the order.
    fn starts(&self, Point(x, _, z): Point<N>, r: Num<N>) -> Option<()> {
        if z == Num::ZERO {
            return None;
        }
        // The coordinate is X/Z², and r is what is left of it modulo n, which is a
        // little below the size of the field.
        let (f, n) = (&self.field, &self.order);
        let zz = f.square(z);
        let same = |r| f.mul(f.encode(r), zz) == x;
        let above = r.sub(f.m.sub(n.m).0).1 == 1;
        (same(r) || above && same(f.add(r, n.m))).then_some(())
    }
}

/// A curve that a certificate can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name {
    P256,
    P384,
    P521,
    Brainpool256,
    Brainpool384,
    Brainpool512,
    /// That of SM2 (draft-shen-sm2-ecdsa-02 appendix D). It has its own signatures and its own
    /// encryption, and ECDSA and ECDH leave it alone.
    Sm2,
}
impl Name {
    /// The curve of an object identifier (RFC 5480 section 2.1.1.1, and RFC
    /// 5639 section 4.1).
    pub fn of(oid: &[u8]) -> Option<Self> {
        const ALL: [Name; 7] = [
            Name::P256,
            Name::P384,
            Name::P521,
            Name::Brainpool256,
            Name::Brainpool384,
            Name::Brainpool512,
            Name::Sm2,
        ];
        ALL.into_iter().find(|name| name.oid() == oid)
    }
    /// The curve's object identifier.
    pub fn oid(self) -> &'static [u8] {
        match self {
            Self::P256 => b"\x2a\x86\x48\xce\x3d\x03\x01\x07",
            Self::P384 => b"\x2b\x81\x04\x00\x22",
            Self::P521 => b"\x2b\x81\x04\x00\x23",
            Self::Brainpool256 => b"\x2b\x24\x03\x03\x02\x08\x01\x01\x07",
            Self::Brainpool384 => b"\x2b\x24\x03\x03\x02\x08\x01\x01\x0b",
            Self::Brainpool512 => b"\x2b\x24\x03\x03\x02\x08\x01\x01\x0d",
            Self::Sm2 => b"\x2a\x81\x1c\xcf\x55\x01\x82\x2d",
        }
    }
    /// The bytes of a coordinate.
    pub fn size(self) -> usize {
        match self {
            Self::P256 | Self::Brainpool256 | Self::Sm2 => 32,
            Self::P384 | Self::Brainpool384 => 48,
            Self::P521 => 66,
            Self::Brainpool512 => 64,
        }
    }
    /// Whether the key made this signature: one of SM2 for its curve, and one of ECDSA for each
    /// other.
    pub fn verify(self, key: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> bool {
        let found = match self {
            Self::P256 => P256.verify(key, digest, r, s),
            Self::P384 => P384.verify(key, digest, r, s),
            Self::P521 => P521.verify(key, digest, r, s),
            Self::Brainpool256 => BRAINPOOL_P256.verify(key, digest, r, s),
            Self::Brainpool384 => BRAINPOOL_P384.verify(key, digest, r, s),
            Self::Brainpool512 => BRAINPOOL_P512.verify(key, digest, r, s),
            Self::Sm2 => SM2.verify_sm2(key, digest, r, s),
        };
        found.is_some()
    }
    /// The numbers that make the curve, each in as many bytes as a coordinate has: the field, both
    /// coefficients, the generator as an uncompressed point, and the order.
    pub fn numbers(self) -> [Vec<u8>; 5] {
        match self {
            Self::P256 => P256.numbers(),
            Self::P384 => P384.numbers(),
            Self::P521 => P521.numbers(),
            Self::Brainpool256 => BRAINPOOL_P256.numbers(),
            Self::Brainpool384 => BRAINPOOL_P384.numbers(),
            Self::Brainpool512 => BRAINPOOL_P512.numbers(),
            Self::Sm2 => SM2.numbers(),
        }
    }
    /// Whether these bytes are a public point of this curve.
    pub fn holds(self, point: &[u8]) -> bool {
        match self {
            Self::P256 => P256.holds(point),
            Self::P384 => P384.holds(point),
            Self::P521 => P521.holds(point),
            Self::Brainpool256 => BRAINPOOL_P256.holds(point),
            Self::Brainpool384 => BRAINPOOL_P384.holds(point),
            Self::Brainpool512 => BRAINPOOL_P512.holds(point),
            Self::Sm2 => SM2.holds(point),
        }
    }
    /// The public point with both coordinates of one with the first alone. None if the curve has
    /// no such point.
    pub fn whole(self, point: &[u8]) -> Option<Vec<u8>> {
        match self {
            Self::P256 => P256.whole(point),
            Self::P384 => P384.whole(point),
            Self::P521 => P521.whole(point),
            Self::Brainpool256 => BRAINPOOL_P256.whole(point),
            Self::Brainpool384 => BRAINPOOL_P384.whole(point),
            Self::Brainpool512 => BRAINPOOL_P512.whole(point),
            Self::Sm2 => SM2.whole(point),
        }
    }
    /// A key from a file: a number from 1 to n-1.
    pub fn key(self, bytes: &[u8]) -> Option<Box<dyn Scalar>> {
        Some(match self {
            Self::P256 => Box::new(Secret::key(bytes, &P256)?),
            Self::P384 => Box::new(Secret::key(bytes, &P384)?),
            Self::P521 => Box::new(Secret::key(bytes, &P521)?),
            Self::Brainpool256 => Box::new(Secret::key(bytes, &BRAINPOOL_P256)?),
            Self::Brainpool384 => Box::new(Secret::key(bytes, &BRAINPOOL_P384)?),
            Self::Brainpool512 => Box::new(Secret::key(bytes, &BRAINPOOL_P512)?),
            Self::Sm2 => Box::new(Secret::key(bytes, &SM2)?),
        })
    }
    /// A key from random bits, of which there are at least 64 more than the
    /// order has.
    pub fn secret(self, seed: &[u8; 80]) -> Box<dyn Scalar> {
        let seed = &seed[..self.size() + 14];
        match self {
            Self::P256 => Box::new(Secret::new(seed, &P256)),
            Self::P384 => Box::new(Secret::new(seed, &P384)),
            Self::P521 => Box::new(Secret::new(seed, &P521)),
            Self::Brainpool256 => Box::new(Secret::new(seed, &BRAINPOOL_P256)),
            Self::Brainpool384 => Box::new(Secret::new(seed, &BRAINPOOL_P384)),
            Self::Brainpool512 => Box::new(Secret::new(seed, &BRAINPOOL_P512)),
            Self::Sm2 => Box::new(Secret::new(seed, &SM2)),
        }
    }
}

/// A private key, for ECDHE or ECDSA.
pub trait Scalar: Send + Sync {
    /// The uncompressed public point.
    fn public(&self) -> Vec<u8>;
    /// The number itself, in as many bytes as a coordinate has.
    fn secret(&self) -> Hidden;
    /// The first coordinate of the shared point. None when the bytes are no
    /// point of the curve.
    fn shared(&self, peer: &[u8]) -> Option<Vec<u8>>;
    /// The whole shared point, in the form of a public one. Whoever takes it wipes it.
    fn product(&self, peer: &[u8]) -> Option<Vec<u8>>;
    /// The r and s of FIPS 186-5 section 6.4.1, with the nonce of RFC 6979.
    /// `mac` is HMAC with the hash that made the digest.
    fn sign(&self, digest: &[u8], mac: Mac) -> Option<(Vec<u8>, Vec<u8>)>;
    /// The r and s of SM2 (draft-shen-sm2-ecdsa-02 section 5.2) with a number that no one else
    /// may know. None for the rare number that gives none.
    fn sign_sm2(&self, digest: &[u8], nonce: &Hidden) -> Option<(Vec<u8>, Vec<u8>)>;
    /// Whether the public point that the file has with the number is the one of the number.
    fn is_matched(&self) -> bool {
        true
    }
}
/// A number whose file has the public point of another one. It works like any other, and a check
/// of the key tells it.
pub(crate) struct Unmatched(pub Box<dyn Scalar>);
impl Scalar for Unmatched {
    fn public(&self) -> Vec<u8> {
        self.0.public()
    }
    fn secret(&self) -> Hidden {
        self.0.secret()
    }
    fn shared(&self, peer: &[u8]) -> Option<Vec<u8>> {
        self.0.shared(peer)
    }
    fn product(&self, peer: &[u8]) -> Option<Vec<u8>> {
        self.0.product(peer)
    }
    fn sign(&self, digest: &[u8], mac: Mac) -> Option<(Vec<u8>, Vec<u8>)> {
        self.0.sign(digest, mac)
    }
    fn sign_sm2(&self, digest: &[u8], nonce: &Hidden) -> Option<(Vec<u8>, Vec<u8>)> {
        self.0.sign_sm2(digest, nonce)
    }
    fn is_matched(&self) -> bool {
        false
    }
}
type Mac<'a> = &'a dyn Fn(&[u8], &[u8]) -> Vec<u8>;

/// A private scalar and its curve.
struct Secret<const N: usize>(Num<N>, &'static Curve<N>);
impl<const N: usize> Drop for Secret<N> {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.0 .0);
    }
}

impl<const N: usize> Secret<N> {
    /// Extra random bits (FIPS 186-5 A.2.1). Map the seed to [1,n-1] without a
    /// rejection loop or secret-dependent division.
    fn new(seed: &[u8], curve: &'static Curve<N>) -> Self {
        let m = curve.order.m.sub(Num::ONE).0;
        let mut k = Num::ZERO;
        for bit in seed
            .iter()
            .flat_map(|b| (0..8).rev().map(move |i| u64::from(b >> i & 1)))
        {
            k = k.add_mod(k, m);
            k = k.select(k.add_mod(Num::ONE, m), bit);
        }
        Self(k.add_mod(Num::ONE, curve.order.m), curve)
    }

    fn key(bytes: &[u8], curve: &'static Curve<N>) -> Option<Self> {
        let head = bytes.len().saturating_sub(8 * N);
        let d = Num::read(&bytes[head..]);
        let fits = bytes[..head].iter().all(|b| *b == 0) && d.sub(curve.order.m).1 == 1;
        (fits && d.zero_bit() == 0).then_some(Self(d, curve))
    }

    /// The digits of the number in base 2^width, the lowest first, each of which is between plus
    /// and minus half of that, and as many as `count`.
    fn digits(&self, width: usize, count: usize) -> Vec<i8> {
        let limb = |i: usize| self.0 .0.get(i).map_or(0, |limb| *limb);
        let mut carry = 0;
        let digit = |i: usize| {
            let (at, shift) = (i * width / 64, i * width % 64);
            let both = u128::from(limb(at + 1)) << 64 | u128::from(limb(at));
            let own = (both >> shift) as i8 & ((1 << width) - 1);
            let own = own + carry;
            // One if it is above the half.
            carry = ((1 << (width - 1)) - own >> 7) & 1;
            own - (carry << width)
        };
        (0..count).map(digit).collect()
    }
    /// Which entry of a table a digit asks for, and whether for the negative of it.
    fn sizes(digit: i8) -> (u64, u64) {
        (digit.unsigned_abs().into(), (digit >> 7) as u64 & 1)
    }

    /// A public point as often as this secret number says, five bits at a time.
    fn multiply(&self, Affine(x, y): Affine<N>) -> Affine<N> {
        let curve = self.1;
        let point = Point(x, y, curve.field.one());
        let f = &curve.field;
        let mut multiples = [Point::INFINITY; 17];
        for i in 1..17 {
            multiples[i] = multiples[i - 1].plus(point, curve);
        }
        let mut acc = Point::INFINITY;
        let mut digits = self.digits(5, 8 * curve.size / 5 + 1);
        for (i, digit) in digits.iter().enumerate().rev() {
            for _ in 0..5 {
                acc = acc.double(curve);
            }
            let (digit, minus) = Self::sizes(*digit);
            let [x, y, z] = pick(&multiples, |own| [own.0, own.1, own.2], digit);
            let mut multiple = Point(x, y, z);
            multiple.1 = multiple.1.select(f.negative(multiple.1), minus);
            let (mut sum, is_same) = acc.add(multiple, curve);
            // The two are the same point only at the end, for a number as far below the order as
            // twice the digit is below zero. Before that they are too small.
            if i == 0 {
                sum = sum.select(acc.double(curve), is_same);
            }
            acc = sum
                .select(multiple, acc.2.zero_bit())
                .select(acc, same(digit, 0));
        }
        bu_sys::wipe(&mut digits);
        // Nonzero scalar, validated finite point, and prime order.
        acc.affine(&curve.field)
    }

    /// The generator as often as this secret number says.
    fn generated(&self) -> Affine<N> {
        let curve = self.1;
        // What makes it quicker takes as long to make as this does about ten times.
        if curve.multiples.get().is_none() && curve.uses.fetch_add(1, Relaxed) < 10 {
            return self.multiply(curve.generator());
        }
        let multiples = curve.multiples.get_or_init(|| curve.multiples());
        let f = &curve.field;
        let mut acc = Point::INFINITY;
        let mut digits = self.digits(6, multiples.len());
        for (multiples, digit) in multiples.iter().zip(&digits) {
            let (digit, minus) = Self::sizes(*digit);
            // The first entry is that for 1, and for 0 none counts.
            let [x, y] = pick(multiples, |own| [own.0, own.1], digit.wrapping_sub(1));
            let mut own = Affine(x, y);
            own.1 = own.1.select(f.negative(own.1), minus);
            // The two are never the same point. The number behind the first is less than half of
            // 64 to the power of this row, and that of the second at least the whole. So they
            // would have to differ by the order, and that is so for a sum below the order only
            // if its quotient by the power is less than a half above a whole number. In the
            // highest row with a digit, it is more than that for each curve here.
            let sum = acc.add_affine(own, curve);
            acc = sum
                .select(Point(own.0, own.1, f.one()), acc.2.zero_bit())
                .select(acc, same(digit, 0));
        }
        bu_sys::wipe(&mut digits);
        acc.affine(f)
    }

    /// A number in as many bytes as a coordinate has.
    fn bytes(&self, x: Num<N>) -> Vec<u8> {
        let mut out = vec![0; 8 * N];
        x.write(&mut out);
        out.split_off(8 * N - self.1.size)
    }
}
impl<const N: usize> Scalar for Secret<N> {
    fn public(&self) -> Vec<u8> {
        let Affine(x, y) = self.generated();
        [vec![4], self.bytes(x), self.bytes(y)].concat()
    }
    fn secret(&self) -> Hidden {
        let mut whole = Hidden(vec![0; 8 * N]);
        self.0.write(&mut whole.0);
        Hidden(whole.0[8 * N - self.1.size..].to_vec())
    }
    fn shared(&self, peer: &[u8]) -> Option<Vec<u8>> {
        let peer = self.1.point(peer)?;
        Some(self.bytes(self.multiply(peer).0))
    }
    fn product(&self, peer: &[u8]) -> Option<Vec<u8>> {
        let peer = self.1.point(peer)?;
        let Affine(x, y) = self.multiply(peer);
        let (x, y) = (Hidden(self.bytes(x)), Hidden(self.bytes(y)));
        Some([&[4], &x.0[..], &y.0].concat())
    }
    fn sign_sm2(&self, digest: &[u8], nonce: &Hidden) -> Option<(Vec<u8>, Vec<u8>)> {
        let n = &self.1.order;
        let k = Self::key(&nonce.0, self.1)?;
        let r = n.add(Num::read(digest).reduce(0, n.m), k.generated().0.reduce(0, n.m));
        let mut above = n.encode(n.add(Num::ONE, self.0));
        let mut inverse = n.inverse(above);
        let mut rest = n.sub(k.0, n.mul(n.encode(r), self.0));
        let s = n.mul(rest, inverse);
        let mut sum = n.add(r, k.0);
        let fits = r != Num::ZERO && sum != Num::ZERO && s != Num::ZERO;
        [&mut above.0, &mut inverse.0, &mut rest.0, &mut sum.0]
            .into_iter()
            .for_each(|own| bu_sys::wipe(own));
        fits.then(|| (self.bytes(r), self.bytes(s)))
    }

    fn sign(&self, digest: &[u8], mac: Mac) -> Option<(Vec<u8>, Vec<u8>)> {
        let n = &self.1.order;
        let size = self.1.size;
        let z = Num::<N>::read(&digest[..digest.len().min(size)]).reduce(0, n.m);
        let bytes = |x| self.bytes(x);
        // RFC 6979 section 3.2, steps b through g.
        let scalar = self.secret();
        let mut v = vec![1; digest.len()];
        let mut k = vec![0; digest.len()];
        for step in 0..2 {
            let mut seed = joined(&[&v, &[step], &scalar.0, &bytes(z)]);
            k = mac(&k, &seed);
            bu_sys::wipe(&mut seed);
            v = mac(&k, &v);
        }
        drop(scalar);
        // Step h. Most orders are close to a power of two, so even a second
        // round is rare. Those of brainpool take one in three times.
        for _ in 0..128 {
            let mut t: Vec<u8> = Vec::with_capacity(2 * size);
            while t.len() < size {
                v = mac(&k, &v);
                t.extend(&v);
            }
            t.truncate(size);
            if size == 66 {
                // P-521 has seven bits less than its bytes.
                for i in (0..size).rev() {
                    t[i] = t[i] >> 7 | if i > 0 { t[i - 1] << 1 } else { 0 };
                }
            }
            let nonce = Self::key(&t, self.1);
            // Who knows it can compute the key from the signature.
            bu_sys::wipe(&mut t);
            if let Some(nonce) = nonce {
                let r = nonce.generated().0.reduce(0, n.m);
                let sum = n.add(z, n.mul(n.encode(r), self.0));
                let s = n.mul(n.inverse(n.encode(nonce.0)), sum);
                if r != Num::ZERO && s != Num::ZERO {
                    [&mut k, &mut v]
                        .into_iter()
                        .for_each(|own| bu_sys::wipe(own));
                    return Some((bytes(r), bytes(s)));
                }
            }
            k = mac(&k, &[&v[..], &[0]].concat());
            v = mac(&k, &v);
        }
        None
    }
}

// SP 800-186 §3.2.1.3.
pub static P256: Curve<4> = Curve {
    size: 32,
    field: Field::new(Num([
        0xffffffffffffffff,
        0x00000000ffffffff,
        0x0000000000000000,
        0xffffffff00000001,
    ])),
    order: Field::new(Num([
        0xf3b9cac2fc632551,
        0xbce6faada7179e84,
        0xffffffffffffffff,
        0xffffffff00000000,
    ])),
    a: None,
    b: Num([
        0x3bce3c3e27d2604b,
        0x651d06b0cc53b0f6,
        0xb3ebbd55769886bc,
        0x5ac635d8aa3a93e7,
    ]),
    gx: Num([
        0xf4a13945d898c296,
        0x77037d812deb33a0,
        0xf8bce6e563a440f2,
        0x6b17d1f2e12c4247,
    ]),
    gy: Num([
        0xcbb6406837bf51f5,
        0x2bce33576b315ece,
        0x8ee7eb4a7c0f9e16,
        0x4fe342e2fe1a7f9b,
    ]),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();

// SP 800-186 §3.2.1.4.
pub static P384: Curve<6> = Curve {
    size: 48,
    field: Field::new(Num([
        0x00000000ffffffff,
        0xffffffff00000000,
        0xfffffffffffffffe,
        0xffffffffffffffff,
        0xffffffffffffffff,
        0xffffffffffffffff,
    ])),
    order: Field::new(Num([
        0xecec196accc52973,
        0x581a0db248b0a77a,
        0xc7634d81f4372ddf,
        0xffffffffffffffff,
        0xffffffffffffffff,
        0xffffffffffffffff,
    ])),
    a: None,
    b: Num([
        0x2a85c8edd3ec2aef,
        0xc656398d8a2ed19d,
        0x0314088f5013875a,
        0x181d9c6efe814112,
        0x988e056be3f82d19,
        0xb3312fa7e23ee7e4,
    ]),
    gx: Num([
        0x3a545e3872760ab7,
        0x5502f25dbf55296c,
        0x59f741e082542a38,
        0x6e1d3b628ba79b98,
        0x8eb1c71ef320ad74,
        0xaa87ca22be8b0537,
    ]),
    gy: Num([
        0x7a431d7c90ea0e5f,
        0x0a60b1ce1d7e819d,
        0xe9da3113b5f0b8c0,
        0xf8f41dbd289a147c,
        0x5d9e98bf9292dc29,
        0x3617de4a96262c6f,
    ]),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();

// SEC 2 section 2.4.1. OpenPGP has it, but no certificate here, so `Name` does not.
pub static SECP256K1: Curve<4> = Curve {
    size: 32,
    field: Field::new(Num::hex(
        "fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f",
    )),
    order: Field::new(Num::hex(
        "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141",
    )),
    a: Some(Num::ZERO),
    b: Num::hex("0000000000000000000000000000000000000000000000000000000000000007"),
    gx: Num::hex("79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"),
    gy: Num::hex("483ada7726a3c4655da4fbfc0e1108a8fd17b448a68554199c47d08ffb10d4b8"),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();

// draft-shen-sm2-ecdsa-02 appendix D.
pub static SM2: Curve<4> = Curve {
    size: 32,
    field: Field::new(Num::hex(
        "fffffffeffffffffffffffffffffffffffffffff00000000ffffffffffffffff",
    )),
    order: Field::new(Num::hex(
        "fffffffeffffffffffffffffffffffff7203df6b21c6052b53bbf40939d54123",
    )),
    a: None,
    b: Num::hex("28e9fa9e9d9f5e344d5a9e4bcf6509a7f39789f515ab8f92ddbcbd414d940e93"),
    gx: Num::hex("32c4ae2c1f1981195f9904466a39c9948fe30bbff2660be1715a4589334c74c7"),
    gy: Num::hex("bc3736a2f4f6779c59bdcee36b692153d0a9877cc62a474002df32e52139f0a0"),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();

// The first curve of the examples of draft-shen-sm2-ecdsa-02 appendix A.2.
#[cfg(test)]
static EXAMPLE: Curve<4> = Curve {
    size: 32,
    field: Field::new(Num::hex(
        "8542d69e4c044f18e8b92435bf6ff7de457283915c45517d722edb8b08f1dfc3",
    )),
    order: Field::new(Num::hex(
        "8542d69e4c044f18e8b92435bf6ff7dd297720630485628d5ae74ee7c32e79b7",
    )),
    a: Some(Num::hex(
        "787968b4fa32c3fd2417842e73bbfeff2f3c848b6831d7e0ec65228b3937e498",
    )),
    b: Num::hex("63e4c6d3b23b0c849cf84241484bfe48f61d59a5b16ba06e6e12d1da27c5249a"),
    gx: Num::hex("421debd61b62eab6746434ebc3cc315e32220b3badd50bdc4c4e6c147fedd43d"),
    gy: Num::hex("0680512bcbb42c07d47349d2153b70c4e5d7fdfcbfa36ea1a85841b9e46e09a2"),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();
/// A key of that curve, what the curve is made of, and whether a key made a signature.
#[cfg(test)]
pub fn example(secret: &[u8]) -> (Box<dyn Scalar>, [Vec<u8>; 5]) {
    (Box::new(Secret::key(secret, &EXAMPLE).unwrap()), EXAMPLE.numbers())
}
#[cfg(test)]
pub fn example_verifies(key: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> bool {
    EXAMPLE.verify_sm2(key, digest, r, s).is_some()
}

// RFC 5639 §3.
pub static BRAINPOOL_P256: Curve<4> = Curve {
    size: 32,
    field: Field::new(Num::hex(
        "a9fb57dba1eea9bc3e660a909d838d726e3bf623d52620282013481d1f6e5377",
    )),
    order: Field::new(Num::hex(
        "a9fb57dba1eea9bc3e660a909d838d718c397aa3b561a6f7901e0e82974856a7",
    )),
    a: Some(Num::hex(
        "7d5a0975fc2c3057eef67530417affe7fb8055c126dc5c6ce94a4b44f330b5d9",
    )),
    b: Num::hex("26dc5c6ce94a4b44f330b5d9bbd77cbf958416295cf7e1ce6bccdc18ff8c07b6"),
    gx: Num::hex("8bd2aeb9cb7e57cb2c4b482ffc81b7afb9de27e1e3bd23c23a4453bd9ace3262"),
    gy: Num::hex("547ef835c3dac4fd97f8461a14611dc9c27745132ded8e545c1d54c72f046997"),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();

// RFC 5639 §3.
pub static BRAINPOOL_P384: Curve<6> = Curve {
    size: 48,
    field: Field::new(Num::hex(
        "8cb91e82a3386d280f5d6f7e50e641df152f7109ed5456b412b1da197fb71123acd3a729901d1a71874700133107ec53",
    )),
    order: Field::new(Num::hex(
        "8cb91e82a3386d280f5d6f7e50e641df152f7109ed5456b31f166e6cac0425a7cf3ab6af6b7fc3103b883202e9046565",
    )),
    a: Some(Num::hex(
        "7bc382c63d8c150c3c72080ace05afa0c2bea28e4fb22787139165efba91f90f8aa5814a503ad4eb04a8c7dd22ce2826",
    )),
    b: Num::hex(
        "04a8c7dd22ce28268b39b55416f0447c2fb77de107dcd2a62e880ea53eeb62d57cb4390295dbc9943ab78696fa504c11",
    ),
    gx: Num::hex(
        "1d1c64f068cf45ffa2a63a81b7c13f6b8847a3e77ef14fe3db7fcafe0cbd10e8e826e03436d646aaef87b2e247d4af1e",
    ),
    gy: Num::hex(
        "8abe1d7520f9c2a45cb1eb8e95cfd55262b70b29feec5864e19c054ff99129280e4646217791811142820341263c5315",
    ),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();

// RFC 5639 §3.
pub static BRAINPOOL_P512: Curve<8> = Curve {
    size: 64,
    field: Field::new(Num::hex(
        "aadd9db8dbe9c48b3fd4e6ae33c9fc07cb308db3b3c9d20ed6639cca703308717d4d9b009bc66842aecda12ae6a380e62881ff2f2d82c68528aa6056583a48f3",
    )),
    order: Field::new(Num::hex(
        "aadd9db8dbe9c48b3fd4e6ae33c9fc07cb308db3b3c9d20ed6639cca70330870553e5c414ca92619418661197fac10471db1d381085ddaddb58796829ca90069",
    )),
    a: Some(Num::hex(
        "7830a3318b603b89e2327145ac234cc594cbdd8d3df91610a83441caea9863bc2ded5d5aa8253aa10a2ef1c98b9ac8b57f1117a72bf2c7b9e7c1ac4d77fc94ca",
    )),
    b: Num::hex(
        "3df91610a83441caea9863bc2ded5d5aa8253aa10a2ef1c98b9ac8b57f1117a72bf2c7b9e7c1ac4d77fc94cadc083e67984050b75ebae5dd2809bd638016f723",
    ),
    gx: Num::hex(
        "81aee4bdd82ed9645a21322e9c4c6a9385ed9f70b5d916c1b43b62eef4d0098eff3b1f78e2d0d48d50d1687b93b97d5f7c6d5047406a5e688b352209bcb9f822",
    ),
    gy: Num::hex(
        "7dde385d566332ecc0eabfa9cf7822fdf209f70024a57b1aa000c55b881f8111b2dcde494a5f485e5bca4bd88a2763aed1ca2b2fa8f0540678cd1e0f3ad80892",
    ),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();

// SP 800-186 §3.2.1.5.
pub static P521: Curve<9> = Curve {
    size: 66,
    field: Field::new(Num::hex(
        "01ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    )),
    order: Field::new(Num::hex(
        "01fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffa51868783bf2f966b7fcc0148f709a5d03bb5c9b8899c47aebb6fb71e91386409",
    )),
    a: None,
    b: Num::hex(
        "0051953eb9618e1c9a1f929a21a0b68540eea2da725b99b315f3b8b489918ef109e156193951ec7e937b1652c0bd3bb1bf073573df883d2c34f1ef451fd46b503f00",
    ),
    gx: Num::hex(
        "00c6858e06b70404e9cd9e3ecb662395b4429c648139053fb521f828af606b4d3dbaa14b5e77efe75928fe1dc127a2ffa8de3348b3c1856a429bf97e7e31c2e5bd66",
    ),
    gy: Num::hex(
        "011839296a789a3bc0045c8a5fb42c7d1bd998f54449579b446817afbd17273e662c97ee72995ef42640c550b9013fad0761353c7086a272c24088be94769fd16650",
    ),
    uses: AtomicUsize::new(0),
    multiples: OnceLock::new(),
}
.ready();

#[cfg(test)]
fn bytes(hex: &str) -> Vec<u8> {
    let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
    (0..hex.len()).step_by(2).map(byte).collect()
}
#[test]
fn signature_of_rfc_6979() {
    // Appendix A.2.7, with SHA-512 and the message "sample".
    let key = Name::P521.key(&bytes(concat!(
        "00fad06daa62ba3b25d2fb40133da757205de67f5bb0018fee8c86e1b68c7e75caa8",
        "96eb32f1f47c70855836a6d16fcc1466f6d8fbec67db89ec0c08b0e996b83538"
    )));
    let key = key.unwrap();
    let public = key.public();
    let want = bytes(concat!(
        "0401894550d0785932e00eaa23b694f213f8c3121f86dc97a04e5a7167db4e5bcd371123",
        "d46e45db6b5d5370a7f20fb633155d38ffa16d2bd761dcac474b9a2f5023a4",
        "00493101c962cd4d2fddf782285e64584139c2f91b47f87ff82354d6630f746a28a0db25",
        "741b5b34a828008b22acc23f924faafbd4d33f81ea66956dfeaa2bfdfcf5"
    ));
    assert_eq!(public, want);
    let digest = super::hash(512, b"sample");
    let mac = |key: &[u8], text: &[u8]| super::hmac(512, key, text);
    let (r, s) = key.sign(&digest, &mac).unwrap();
    let want = bytes(concat!(
        "00c328fafcbd79dd77850370c46325d987cb525569fb63c5d3bc53950e6d4c5f174e",
        "25a1ee9017b5d450606add152b534931d7d4e8455cc91f9b15bf05ec36e377fa",
        "00617cce7cf5064806c467f678d3b4080d6f1cc50af26ca209417308281b68af2826",
        "23eaa63e5b5c0723d8b8c37ff0777b1a20f8ccb1dccc43997f1ee0e44da4a67a"
    ));
    assert_eq!([&r[..], &s].concat(), want);
    assert!(Name::P521.verify(&public, &digest, &r, &s));
    assert!(!Name::P521.verify(&public, &digest, &s, &r));
}
#[test]
fn brainpool_of_rfc_7027() {
    // Appendix A.1.
    let key = |hex| Name::Brainpool256.key(&bytes(hex)).unwrap();
    let a = key("81db1ee100150ff2ea338d708271be38300cb54241d79950f77b063039804f1d");
    let b = key("55e40bc41e37e3e2ad25c3c6654511ffa8474a91a0032087593852d3e7d76bd3");
    let want = bytes("89afc39d41d3b327814b80940b042590f96556ec91e6ae7939bce31f3a18bf2b");
    assert_eq!(a.shared(&b.public()), Some(want.clone()));
    assert_eq!(b.shared(&a.public()), Some(want));
}
/// A point has two forms, and half of the numbers are no coordinate of one.
#[test]
fn points_with_one_coordinate() {
    use Name::*;
    for name in [P256, P384, P521, Brainpool256, Brainpool384, Brainpool512, Sm2] {
        let mut signs = [0; 2];
        let mut lost = 0;
        for seed in 1..20 {
            let point = name.secret(&[seed; 80]).public();
            let sign = 2 | point[2 * name.size()] & 1;
            signs[usize::from(sign & 1)] += 1;
            let mut short = [&[sign], &point[1..1 + name.size()]].concat();
            assert_eq!(name.whole(&short), Some(point), "{name:?}");
            short[name.size()] ^= 1;
            lost += usize::from(name.whole(&short).is_none());
        }
        assert!(signs.iter().all(|own| *own > 0) && lost > 0, "{name:?}");
        assert_eq!(name.whole(&[&[2][..], &[255; 66][..name.size()]].concat()), None);
        assert_eq!(name.whole(&[2; 9]), None);
        assert_eq!(name.whole(&[]), None);
    }
}
#[test]
fn signatures_on_every_curve() {
    use Name::*;
    for name in [P256, P384, P521, Brainpool256, Brainpool384, Brainpool512] {
        let key = name.secret(&[7; 80]);
        for bits in [256, 512] {
            let mut digest = super::hash(bits, b"text");
            let mac = |key: &[u8], text: &[u8]| super::hmac(bits, key, text);
            let (r, s) = key.sign(&digest, &mac).unwrap();
            assert!(name.verify(&key.public(), &digest, &r, &s), "{name:?}");
            digest[0] ^= 1;
            assert!(!name.verify(&key.public(), &digest, &r, &s), "{name:?}");
        }
    }
}
/// The sum that a signature needs, against the ladder that secrets go through.
#[test]
fn sums_of_two_points() {
    fn check<const N: usize>(curve: &'static Curve<N>) {
        let (n, one) = (&curve.order, Num::<N>::ONE);
        let last = n.m.sub(one).0;
        let mut seed = [0; 80];
        let mut random = || {
            bu_sys::random_bytes(&mut seed).unwrap();
            Secret::new(&seed[..curve.size + 14], curve).0
        };
        let two = n.add(one, one);
        let fixed = [(one, one, one), (two, last, two), (one, one, last)];
        let some = (0..20).map(|_| (random(), random(), random()));
        let cases: Vec<_> = fixed.into_iter().chain(some).collect();
        // Numbers next to zero and to the order, where two points could be the same one.
        for near in 1..40 {
            let near = Num(std::array::from_fn(|i| if i == 0 { near } else { 0 }));
            for k in [near, n.m.sub(near).0] {
                let want = curve.both(k, Num::ZERO, curve.generator()).affine(&curve.field);
                let key = Secret(k, curve);
                for own in [key.generated(), key.multiply(curve.generator())] {
                    assert!(own.0 == want.0 && own.1 == want.1);
                }
            }
        }
        for (u, v, q) in cases {
            let Affine(x, y) = Secret(q, curve).multiply(curve.generator());
            let f = &curve.field;
            // The same with the multiples that stay.
            for k in [u, v, q] {
                let own = Secret(k, curve).generated();
                let want = Secret(k, curve).multiply(curve.generator());
                assert!(own.0 == want.0 && own.1 == want.1);
            }
            let own = curve.both(u, v, Affine(f.encode(x), f.encode(y)));
            let total = n.add(u, n.mul(n.encode(v), q));
            if total == Num::ZERO {
                assert!(own.2 == Num::ZERO);
                continue;
            }
            let (own, want) = (
                own.affine(f),
                Secret(total, curve).multiply(curve.generator()),
            );
            assert!(own.0 == want.0 && own.1 == want.1);
        }
    }
    check(&P256);
    check(&P384);
    check(&P521);
    check(&SECP256K1);
    check(&BRAINPOOL_P256);
    check(&BRAINPOOL_P384);
    check(&BRAINPOOL_P512);
    check(&SM2);
}
/// A coordinate can be above the order, and r is then what is left of it.
#[test]
fn coordinate_above_the_order() {
    let (f, n) = (&P256.field, &P256.order);
    // The first point there. The modulus is 3 modulo 4, which gives the root.
    let mut x = n.m;
    let y = loop {
        x = x.add_mod(Num::ONE, f.m);
        let own = f.encode(x);
        let rhs = f.add(f.sub(f.mul(f.square(own), own), f.triple(own)), P256.b);
        let quarter = std::array::from_fn(|i| f.m.0[i] >> 2 | f.m.0.get(i + 1).unwrap_or(&0) << 62);
        let y = f.power(rhs, Num(quarter).add_mod(Num::ONE, f.m));
        if f.square(y) == rhs {
            break y;
        }
    };
    let r = x.sub(n.m).0;
    let s = Num::read(&[7; 32]);
    let digest = [9; 32];
    // The key for which the sum is that point: (s point - z generator) / r.
    let w = n.inverse(n.encode(r));
    let u = n.sub(Num::ZERO, n.mul(Num::read(&digest), w));
    let key = P256.both(u, n.mul(s, w), Affine(f.encode(x), y)).affine(f);
    let mut wire = vec![4; 65];
    key.0.write(&mut wire[1..33]);
    key.1.write(&mut wire[33..]);
    let mut own = [[0; 32]; 3];
    r.write(&mut own[0]);
    s.write(&mut own[1]);
    r.add_mod(Num::ONE, n.m).write(&mut own[2]);
    assert!(P256.verify(&wire, &digest, &own[0], &own[1]).is_some());
    assert!(P256.verify(&wire, &digest, &own[2], &own[1]).is_none());
    // An r as large as the order is no answer, although it is the coordinate.
    x.write(&mut own[2]);
    assert!(P256.verify(&wire, &digest, &own[2], &own[1]).is_none());
}
