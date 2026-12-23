//! Short Weierstrass curves with a = -3 and cofactor one (SP 800-186).
//! Field elements use Montgomery form, while wire values and scalar bits use
//! ordinary integers.
use super::num::{Field, Num};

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

    fn double(self, f: &Field<N>) -> Self {
        let Self(x, y, z) = self;
        let zz = f.square(z);
        let yy = f.square(y);
        let m = f.triple(f.mul(f.sub(x, zz), f.add(x, zz)));
        let s = f.twice(f.twice(f.mul(x, yy)));
        let u = f.sub(f.square(m), f.twice(s));
        let v = f.sub(
            f.mul(m, f.sub(s, u)),
            f.twice(f.twice(f.twice(f.square(yy)))),
        );
        Self(u, v, f.twice(f.mul(y, z)))
    }

    fn add(self, Affine(a, b): Affine<N>, f: &Field<N>) -> Self {
        let Self(x, y, z) = self;
        let zz = f.square(z);
        let dx = f.sub(f.mul(a, zz), x);
        let dy = f.sub(f.mul(b, f.mul(zz, z)), y);
        let hh = f.square(dx);
        let hhh = f.mul(hh, dx);
        let v = f.mul(x, hh);
        let u = f.sub(f.sub(f.square(dy), hhh), f.twice(v));
        let sum = Self(
            u,
            f.sub(f.mul(dy, f.sub(v, u)), f.mul(y, hhh)),
            f.mul(z, dx),
        );
        // Opposite points already give Z=0. Compute the equal-point
        // and identity results regardless of the accumulator's value.
        sum.select(self.double(f), dx.zero_bit() & dy.zero_bit())
            .select(Self(a, b, f.one()), z.zero_bit())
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

struct Curve<const N: usize> {
    field: Field<N>,
    order: Field<N>,
    b: Num<N>,
    gx: Num<N>,
    gy: Num<N>,
}

impl<const N: usize> Curve<N> {
    fn generator(&self) -> Affine<N> {
        Affine(self.field.encode(self.gx), self.field.encode(self.gy))
    }

    // RFC 8446 §4.2.8.2. Uncompressed finite points only. Both groups
    // have prime order, so membership needs no further subgroup test.
    fn point(&self, bytes: &[u8]) -> Option<Affine<N>> {
        let xy = bytes.strip_prefix(&[4])?;
        if xy.len() != 16 * N {
            return None;
        }
        let f = &self.field;
        let (x, y) = xy.split_at(8 * N);
        let (x, y) = (Num::read(x), Num::read(y));
        if x.sub(f.m).1 == 0 || y.sub(f.m).1 == 0 {
            return None;
        }
        let (x, y) = (f.encode(x), f.encode(y));
        let rhs = f.add(f.sub(f.mul(f.square(x), x), f.triple(x)), f.encode(self.b));
        (f.square(y) == rhs).then_some(Affine(x, y))
    }

    // FIPS 186-5 §6.4.2. Only verification uses this two-scalar loop.
    // Its inputs, including both scalar bit strings, are public.
    fn verify(&self, key: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> Option<()> {
        let q = self.point(key)?;
        let n = &self.order;
        let scalar = |bytes: &[u8]| {
            let x = Num::read(bytes);
            (bytes.len() <= 8 * N && x != Num::ZERO && x.sub(n.m).1 == 1).then_some(x)
        };
        let (r, s) = (scalar(r)?, scalar(s)?);
        let z = Num::read(&digest[..digest.len().min(8 * N)]).reduce(0, n.m);
        let w = n.inverse(n.encode(s));
        // Multiplying ordinary z and r by Montgomery w cancels R.
        let u = n.mul(z, w);
        let v = n.mul(r, w);
        let g = self.generator();
        let mut acc = Point::INFINITY;
        for (a, b) in u.bits().zip(v.bits()) {
            acc = acc.double(&self.field);
            if a != 0 {
                acc = acc.add(g, &self.field);
            }
            if b != 0 {
                acc = acc.add(q, &self.field);
            }
        }
        if acc.2 == Num::ZERO {
            return None;
        }
        (acc.affine(&self.field).0.reduce(0, n.m) == r).then_some(())
    }
}

pub(super) fn verify(key: &[u8], digest: &[u8], r: &[u8], s: &[u8]) -> bool {
    match key.len() {
        65 => P256.verify(key, digest, r, s).is_some(),
        97 => P384.verify(key, digest, r, s).is_some(),
        _ => false,
    }
}

/// A private scalar on a curve, for ECDHE or ECDSA.
pub(super) struct Secret<const N: usize>(Num<N>, &'static Curve<N>);
pub(super) struct Peer<const N: usize>(Affine<N>);

pub(super) type P256Secret = Secret<4>;
pub(super) type P384Secret = Secret<6>;

impl P256Secret {
    // 384 random bits are 128 more than the order has.
    pub(super) fn p256(seed: [u8; 48]) -> Self {
        Self::new(&seed, &P256)
    }
    pub(super) fn p256_key(bytes: &[u8]) -> Option<Self> {
        Self::key(bytes, &P256)
    }
}
impl P384Secret {
    pub(super) fn p384(seed: [u8; 64]) -> Self {
        Self::new(&seed, &P384)
    }
    pub(super) fn p384_key(bytes: &[u8]) -> Option<Self> {
        Self::key(bytes, &P384)
    }
}

impl<const N: usize> Secret<N> {
    // Extra random bits (FIPS 186-5 A.2.1). Map the seed to [1,n-1]
    // without a rejection loop or secret-dependent division.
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

    /// A key from a file: a number from 1 to n-1.
    fn key(bytes: &[u8], curve: &'static Curve<N>) -> Option<Self> {
        let head = bytes.len().saturating_sub(8 * N);
        let d = Num::read(&bytes[head..]);
        let fits = bytes[..head].iter().all(|b| *b == 0) && d.sub(curve.order.m).1 == 1;
        (fits && d.zero_bit() == 0).then_some(Self(d, curve))
    }

    fn multiply(&self, point: Affine<N>) -> Affine<N> {
        let f = &self.1.field;
        let mut acc = Point::INFINITY;
        for bit in self.0.bits() {
            let doubled = acc.double(f);
            acc = doubled.select(doubled.add(point, f), bit);
        }
        // Nonzero scalar, validated finite point, and prime order.
        acc.affine(f)
    }

    /// The uncompressed public point.
    pub(super) fn public(&self) -> Vec<u8> {
        let Affine(x, y) = self.multiply(self.1.generator());
        let mut out = vec![4; 16 * N + 1];
        x.write(&mut out[1..=8 * N]);
        y.write(&mut out[8 * N + 1..]);
        out
    }

    pub(super) fn peer(&self, bytes: &[u8]) -> Option<Peer<N>> {
        self.1.point(bytes).map(Peer)
    }

    pub(super) fn shared(&self, peer: Peer<N>) -> Vec<u8> {
        let mut x = vec![0; 8 * N];
        self.multiply(peer.0).0.write(&mut x);
        x
    }

    /// The r and s of FIPS 186-5 section 6.4.1, with the nonce of RFC 6979.
    /// `mac` is HMAC with the hash that made the digest.
    pub(super) fn sign(
        &self,
        digest: &[u8],
        mac: impl Fn(&[u8], &[u8]) -> Vec<u8>,
    ) -> Option<(Vec<u8>, Vec<u8>)> {
        let n = &self.1.order;
        let z = Num::<N>::read(&digest[..digest.len().min(8 * N)]).reduce(0, n.m);
        let bytes = |x: Num<N>| {
            let mut out = vec![0; 8 * N];
            x.write(&mut out);
            out
        };
        // RFC 6979 section 3.2, steps b through g.
        let seed = [bytes(self.0), bytes(z)].concat();
        let mut v = vec![1; digest.len()];
        let mut k = vec![0; digest.len()];
        for step in 0..2 {
            k = mac(&k, &[&v[..], &[step], &seed].concat());
            v = mac(&k, &v);
        }
        // Step h. The order is within 2^-32 of a power of two, so even a
        // second round is rare.
        for _ in 0..8 {
            let mut t = Vec::new();
            while t.len() < 8 * N {
                v = mac(&k, &v);
                t.extend(&v);
            }
            if let Some(nonce) = Self::key(&t[..8 * N], self.1) {
                let r = nonce.multiply(self.1.generator()).0.reduce(0, n.m);
                let sum = n.add(z, n.mul(n.encode(r), self.0));
                let s = n.mul(n.inverse(n.encode(nonce.0)), sum);
                if r != Num::ZERO && s != Num::ZERO {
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
static P256: Curve<4> = Curve {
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
};

// SP 800-186 §3.2.1.4.
static P384: Curve<6> = Curve {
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
};
