//! EdDSA over edwards25519 and edwards448 (RFC 8032), without a context. The
//! time does not depend on the private key.
use super::num::{Field, Num};
use bu_hash::Shake;

/// The curve ax² + y² = 1 + dx²y², where a is 1, or -1 for edwards25519.
struct Curve<const N: usize> {
    /// The bytes of a point: a coordinate, and one bit of the other.
    size: usize,
    field: Field<N>,
    /// The order of the base point.
    order: Field<N>,
    /// How many times two divides the order of the curve.
    cofactor: usize,
    minus: bool,
    d: Num<N>,
    gx: Num<N>,
    gy: Num<N>,
    /// The hash of these parts, or of a private key alone.
    hash: fn(parts: &[&[u8]], private: bool) -> Vec<u8>,
}

/// X/Z and Y/Z, and T with XY = ZT.
#[derive(Clone, Copy)]
struct Point<const N: usize>([Num<N>; 4]);
impl<const N: usize> Point<N> {
    fn select(self, other: Self, bit: u64) -> Self {
        Self(std::array::from_fn(|i| self.0[i].select(other.0[i], bit)))
    }
}

impl<const N: usize> Curve<N> {
    fn point(&self, x: Num<N>, y: Num<N>) -> Point<N> {
        let f = &self.field;
        Point([x, y, f.one(), f.mul(x, y)])
    }
    fn base(&self) -> Point<N> {
        let f = &self.field;
        self.point(f.encode(self.gx), f.encode(self.gy))
    }
    /// The complete law of Hisil, Wong, Carter, and Dawson, "Twisted Edwards
    /// Curves Revisited", section 3.1. It holds for each two points, as d is no
    /// square.
    fn add(&self, one: Point<N>, two: Point<N>) -> Point<N> {
        let f = &self.field;
        let ([x1, y1, z1, t1], [x2, y2, z2, t2]) = (one.0, two.0);
        let a = f.mul(x1, x2);
        let b = f.mul(y1, y2);
        let c = f.mul(f.mul(t1, t2), f.encode(self.d));
        let d = f.mul(z1, z2);
        let e = f.sub(f.sub(f.mul(f.add(x1, y1), f.add(x2, y2)), a), b);
        let (u, g) = (f.sub(d, c), f.add(d, c));
        let h = if self.minus { f.add(b, a) } else { f.sub(b, a) };
        Point([f.mul(e, u), f.mul(g, h), f.mul(u, g), f.mul(e, h)])
    }
    fn multiply(&self, point: Point<N>, scalar: Num<N>) -> Point<N> {
        let mut acc = self.point(Num::ZERO, self.field.one());
        for bit in scalar.bits() {
            acc = self.add(acc, acc);
            acc = acc.select(self.add(acc, point), bit);
        }
        acc
    }
    /// The bytes of a number, the lowest first.
    fn bytes(&self, x: Num<N>) -> Vec<u8> {
        let mut out: Vec<u8> = x.0.into_iter().flat_map(u64::to_le_bytes).collect();
        out.resize(self.size, 0);
        out
    }
    fn encode(&self, point: Point<N>) -> Vec<u8> {
        let f = &self.field;
        let [x, y, z, _] = point.0;
        let inverse = f.inverse(z);
        let (x, y) = (f.decode(f.mul(x, inverse)), f.decode(f.mul(y, inverse)));
        let mut out = self.bytes(y);
        out[self.size - 1] |= (x.0[0] as u8 & 1) << 7;
        out
    }
    /// The point of public bytes (sections 5.1.3 and 5.2.3).
    fn decode(&self, bytes: &[u8]) -> Option<Point<N>> {
        let f = &self.field;
        let mut raw = bytes.to_vec();
        let last = raw.last_mut().filter(|_| bytes.len() == self.size)?;
        let sign = *last >> 7;
        *last &= 127;
        if raw[8 * N..].iter().any(|b| *b != 0) {
            return None;
        }
        raw.truncate(8 * N);
        raw.reverse();
        let y = Num::read(&raw);
        if y.sub(f.m).1 == 0 {
            return None;
        }
        let y = f.encode(y);
        let square = f.square(y);
        // a x² (1 - (d/a) y²) = 1 - y², for both signs of a.
        let top = if self.minus {
            f.sub(square, f.one())
        } else {
            f.sub(f.one(), square)
        };
        let part = f.mul(f.encode(self.d), square);
        let bottom = if self.minus {
            f.add(part, f.one())
        } else {
            f.sub(f.one(), part)
        };
        let want = f.mul(top, f.inverse(bottom));
        let mut x = self.root(want);
        if f.square(x) != want {
            return None;
        }
        let odd = f.decode(x).0[0] as u8 & 1;
        if x == Num::ZERO && sign == 1 {
            return None;
        }
        if odd != sign {
            x = f.negative(x);
        }
        Some(self.point(x, y))
    }
    /// A square root of a public number, if it has one.
    fn root(&self, a: Num<N>) -> Num<N> {
        let f = &self.field;
        let shift = |x: Num<N>, by: u32| {
            let next = |i: usize| x.0.get(i + 1).map_or(0, |next| next << (64 - by));
            Num(std::array::from_fn(|i| x.0[i] >> by | next(i)))
        };
        if f.m.0[0] % 4 == 3 {
            // (p+1)/4 is one more than what is left of p after two shifts.
            return f.mul(f.power(a, shift(f.m, 2)), a);
        }
        // Here p is 5 modulo 8, so (p+3)/8 is one more than p/8.
        let x = f.mul(f.power(a, shift(f.m, 3)), a);
        if f.square(x) == a {
            return x;
        }
        let two = f.encode(f.twice(Num::ONE));
        f.mul(x, f.power(two, shift(f.m, 2)))
    }
    /// A hash as a number, whose first byte is the lowest.
    fn number(&self, hash: &[u8]) -> Num<N> {
        self.order.whole(hash.iter().rev().copied())
    }
    fn verify(&self, key: &[u8], message: &[u8], signature: &[u8]) -> Option<()> {
        if signature.len() != 2 * self.size {
            return None;
        }
        let (r, s) = signature.split_at(self.size);
        let mut s = s.to_vec();
        s.reverse();
        let (front, s) = s.split_at(self.size - 8 * N);
        let scalar = Num::read(s);
        if front.iter().any(|b| *b != 0) || scalar.sub(self.order.m).1 == 0 {
            return None;
        }
        let point = self.decode(key)?;
        // With a key whose order divides the cofactor, anyone can sign.
        let small = (0..self.cofactor).fold(point, |point, _| self.add(point, point));
        if self.encode(small) == self.encode(self.point(Num::ZERO, self.field.one())) {
            return None;
        }
        let k = self.number(&(self.hash)(&[r, key, message], false));
        let [x, y, z, t] = point.0;
        let f = &self.field;
        let minus = Point([f.negative(x), y, z, f.negative(t)]);
        let left = self.multiply(self.base(), scalar);
        let sum = self.add(left, self.multiply(minus, k));
        (self.encode(sum) == r).then_some(())
    }
    /// The number behind a private key, and what its nonces come from (sections
    /// 5.1.5 and 5.2.5).
    fn secret(&self, seed: &[u8]) -> (Num<N>, Vec<u8>) {
        let mut low = (self.hash)(&[seed], true);
        let prefix = low.split_off(self.size);
        let top = 64 * N - 1 - self.field.m.0[N - 1].leading_zeros() as usize;
        low.truncate(8 * N);
        low.reverse();
        let mut scalar = Num::read(&low);
        bu_sys::wipe(&mut low);
        scalar.0[0] &= !((1 << self.cofactor) - 1);
        scalar.0[N - 1] &= u64::MAX >> (63 - top % 64);
        scalar.0[N - 1] |= 1 << (top % 64);
        (scalar, prefix)
    }
    fn public(&self, seed: &[u8]) -> Vec<u8> {
        let (scalar, mut prefix) = self.secret(seed);
        bu_sys::wipe(&mut prefix);
        self.encode(self.multiply(self.base(), scalar))
    }
    fn sign(&self, seed: &[u8], message: &[u8]) -> Vec<u8> {
        let (scalar, mut prefix) = self.secret(seed);
        let key = self.encode(self.multiply(self.base(), scalar));
        let n = &self.order;
        let mut hash = (self.hash)(&[&prefix, message], false);
        let nonce = self.number(&hash);
        [&mut hash, &mut prefix]
            .into_iter()
            .for_each(|own| bu_sys::wipe(own));
        let r = self.encode(self.multiply(self.base(), nonce));
        let k = self.number(&(self.hash)(&[&r, &key, message], false));
        // The scalar can be above the order, which it is reduced by first.
        let mut whole = self.bytes(scalar);
        let scalar = self.number(&whole);
        bu_sys::wipe(&mut whole);
        let s = n.add(nonce, n.mul(n.encode(k), scalar));
        [r, self.bytes(s)].concat()
    }
}

fn sha512(parts: &[&[u8]], _: bool) -> Vec<u8> {
    let mut all = super::joined(parts);
    let hash = super::hash(512, &all);
    // Each hash but that of a check has a secret in it.
    bu_sys::wipe(&mut all);
    hash
}
fn shake256(parts: &[&[u8]], private: bool) -> Vec<u8> {
    // Section 5.2: the name, no hash of the message, and no context.
    let front: &[u8] = if private { b"" } else { b"SigEd448\0\0" };
    let mut own = Shake::of(256, front);
    parts.iter().for_each(|part| own.update(part));
    let mut out = vec![0; 114];
    own.read(&mut out);
    out
}

static ED25519: Curve<4> = Curve {
    size: 32,
    field: Field::new(Num::hex(
        "7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffed",
    )),
    order: Field::new(Num::hex(
        "1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed",
    )),
    cofactor: 3,
    minus: true,
    d: Num::hex("52036cee2b6ffe738cc740797779e89800700a4d4141d8ab75eb4dca135978a3"),
    gx: Num::hex("216936d3cd6e53fec0a4e231fdd6dc5c692cc7609525a7b2c9562d608f25d51a"),
    gy: Num::hex("6666666666666666666666666666666666666666666666666666666666666658"),
    hash: sha512,
};
static ED448: Curve<7> = Curve {
    size: 57,
    field: Field::new(Num::hex(
        "fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    )),
    order: Field::new(Num::hex(
        "3fffffffffffffffffffffffffffffffffffffffffffffffffffffff7cca23e9c44edb49aed63690216cc2728dc58f552378c292ab5844f3",
    )),
    cofactor: 2,
    minus: false,
    // This is -39081.
    d: Num::hex(
        "fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffff6756",
    ),
    gx: Num::hex(
        "4f1970c66bed0ded221d15a622bf36da9e146570470f1767ea6de324a3d3a46412ae1af72ab66511433b80e18b00938e2626a82bc70cc05e",
    ),
    gy: Num::hex(
        "693f46716eb6bc248876203756c9c7624bea73736ca3984087789c1e05a0c2d73ad3ff1ce67c39c4fdbd132c4ed7c8ad9808795bf230fa14",
    ),
    hash: shake256,
};

/// The two curves that certificates use (RFC 8410).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name {
    Ed25519,
    Ed448,
}
impl Name {
    pub fn of(oid: &[u8]) -> Option<Self> {
        [Self::Ed25519, Self::Ed448]
            .into_iter()
            .find(|name| name.oid() == oid)
    }
    /// The object identifier (RFC 8410 section 3).
    pub fn oid(self) -> &'static [u8] {
        match self {
            Self::Ed25519 => &[43, 101, 112],
            Self::Ed448 => &[43, 101, 113],
        }
    }
    /// The bytes of a key, private or public.
    pub fn size(self) -> usize {
        match self {
            Self::Ed25519 => ED25519.size,
            Self::Ed448 => ED448.size,
        }
    }
    pub fn verify(self, key: &[u8], message: &[u8], signature: &[u8]) -> bool {
        let found = match self {
            Self::Ed25519 => ED25519.verify(key, message, signature),
            Self::Ed448 => ED448.verify(key, message, signature),
        };
        found.is_some()
    }
    pub fn public(self, seed: &[u8]) -> Vec<u8> {
        match self {
            Self::Ed25519 => ED25519.public(seed),
            Self::Ed448 => ED448.public(seed),
        }
    }
    pub fn sign(self, seed: &[u8], message: &[u8]) -> Vec<u8> {
        match self {
            Self::Ed25519 => ED25519.sign(seed, message),
            Self::Ed448 => ED448.sign(seed, message),
        }
    }
}

/// Without the check of the key, the base point and 1 would be the signature of
/// every message under the first of these keys.
#[test]
fn keys_of_small_order() {
    fn both<const N: usize>(name: Name, curve: &Curve<N>) {
        let f = &curve.field;
        let mut one = curve.bytes(Num::ONE);
        let signature = [curve.encode(curve.base()), one.clone()].concat();
        let two = curve.encode(curve.point(Num::ZERO, f.negative(f.one())));
        for message in 0..8u8 {
            assert!(!name.verify(&one, &[message], &signature));
            assert!(!name.verify(&two, &[message], &signature));
        }
        // The square root of -1 or 1 is a point of order 4 on both curves.
        one[0] = 0;
        assert!(curve.decode(&one).is_some());
        assert!(!name.verify(&one, b"", &signature));
    }
    both(Name::Ed25519, &ED25519);
    both(Name::Ed448, &ED448);
}
#[test]
fn examples_of_rfc_8032() {
    let hex = |s: &str| -> Vec<u8> {
        let byte = |i| u8::from_str_radix(&s[i..i + 2], 16).unwrap();
        (0..s.len()).step_by(2).map(byte).collect()
    };
    for (name, seed, public, message, signature) in [
        // Section 7.1, tests 1 and 3.
        (
            Name::Ed25519,
            "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "",
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ),
        (
            Name::Ed25519,
            "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
            "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
            "af82",
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        ),
        // Section 7.4, the first two.
        (
            Name::Ed448,
            "6c82a562cb808d10d632be89c8513ebf6c929f34ddfa8c9f63c9960ef6e348a3528c8a3fcc2f044e39a3fc5b94492f8f032e7549a20098f95b",
            "5fd7449b59b461fd2ce787ec616ad46a1da1342485a70e1f8a0ea75d80e96778edf124769b46c7061bd6783df1e50f6cd1fa1abeafe8256180",
            "",
            "533a37f6bbe457251f023c0d88f976ae2dfb504a843e34d2074fd823d41a591f2b233f034f628281f2fd7a22ddd47d7828c59bd0a21bfd3980ff0d2028d4b18a9df63e006c5d1c2d345b925d8dc00b4104852db99ac5c7cdda8530a113a0f4dbb61149f05a7363268c71d95808ff2e652600",
        ),
        (
            Name::Ed448,
            "c4eab05d357007c632f3dbb48489924d552b08fe0c353a0d4a1f00acda2c463afbea67c5e8d2877c5e3bc397a659949ef8021e954e0a12274e",
            "43ba28f430cdff456ae531545f7ecd0ac834a55d9358c0372bfa0c6c6798c0866aea01eb00742802b8438ea4cb82169c235160627b4c3a9480",
            "03",
            "26b8f91727bd62897af15e41eb43c377efb9c610d48f2335cb0bd0087810f4352541b143c4b981b7e18f62de8ccdf633fc1bf037ab7cd779805e0dbcc0aae1cbcee1afb2e027df36bc04dcecbf154336c19f0af7e0a6472905e799f1953d2a0ff3348ab21aa4adafd1d234441cf807c03a00",
        ),
    ] {
        let [seed, public, message] = [seed, public, message].map(hex);
        let mut signature = hex(signature);
        assert_eq!(name.public(&seed), public);
        assert_eq!(name.sign(&seed, &message), signature);
        assert!(name.verify(&public, &message, &signature));
        assert!(!name.verify(&public, b"other", &signature));
        let size = name.size();
        signature[size] ^= 1;
        assert!(!name.verify(&public, &message, &signature));
        signature[size] ^= 1;
        signature[size..].fill(255);
        assert!(!name.verify(&public, &message, &signature));
        assert!(!name.verify(&public[1..], &message, &signature));
    }
}
