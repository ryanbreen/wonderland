//! ML-KEM (FIPS 203). The time does not depend on secrets: a multiplication
//! stands for each division, and no secret chooses a branch or an index.
use super::ct_eq;
use bu_hash::Shake;

const Q: u32 = 3329;
type Poly = [u16; 256];

/// The parameters of section 8 for a rank of 2, 3, or 4.
#[derive(Clone, Copy)]
struct Size {
    rank: usize,
    eta: usize,
    /// The bits that are left of the coefficients of a ciphertext.
    du: usize,
    dv: usize,
}
impl Size {
    const fn new(rank: usize) -> Self {
        let eta = if rank == 2 { 3 } else { 2 };
        let (du, dv) = if rank == 4 { (11, 5) } else { (10, 4) };
        Self { rank, eta, du, dv }
    }
    fn public(self) -> usize {
        384 * self.rank + 32
    }
    fn ciphertext(self) -> usize {
        32 * (self.du * self.rank + self.dv)
    }
}

/// A number below 2^26 modulo q.
fn reduce(x: u32) -> u16 {
    // The quotient is right, or one too small.
    let quotient = ((u64::from(x) * 20_158) >> 26) as u32;
    once(x - quotient * Q)
}
/// A number below 2q modulo q.
fn once(x: u32) -> u16 {
    let less = x.wrapping_sub(Q);
    less.wrapping_add(Q & (less >> 31).wrapping_neg()) as u16
}
fn plus(a: &Poly, b: &Poly) -> Poly {
    std::array::from_fn(|i| once(u32::from(a[i]) + u32::from(b[i])))
}
fn minus(a: &Poly, b: &Poly) -> Poly {
    std::array::from_fn(|i| once(u32::from(a[i]) + Q - u32::from(b[i])))
}
/// 17 to the power of the seven bits of `i` in reverse, or of twice that and one
/// more (appendix A).
const fn zeta(i: usize, odd: bool) -> u32 {
    let mut exponent = (i as u8).reverse_bits() >> 1;
    if odd {
        exponent = 2 * exponent + 1;
    }
    let mut x = 1;
    while exponent > 0 {
        x = x * 17 % Q;
        exponent -= 1;
    }
    x
}
struct Tables {
    zetas: [u32; 128],
    odd: [u32; 128],
}
static TABLES: Tables = Tables::new();
impl Tables {
    const fn new() -> Self {
        let (mut zetas, mut odd) = ([0; 128], [0; 128]);
        let mut i = 0;
        while i < 128 {
            zetas[i] = zeta(i, false);
            odd[i] = zeta(i, true);
            i += 1;
        }
        Self { zetas, odd }
    }
    /// Algorithm 9.
    fn ntt(&self, mut f: Poly) -> Poly {
        let mut i = 1;
        for len in [128, 64, 32, 16, 8, 4, 2] {
            for block in f.chunks_exact_mut(2 * len) {
                let zeta = self.zetas[i];
                i += 1;
                let (low, high) = block.split_at_mut(len);
                for (a, b) in low.iter_mut().zip(high) {
                    let t = u32::from(reduce(zeta * u32::from(*b)));
                    let x = u32::from(*a);
                    *b = once(x + Q - t);
                    *a = once(x + t);
                }
            }
        }
        f
    }
    /// Algorithm 10.
    fn back(&self, mut f: Poly) -> Poly {
        let mut i = 127;
        for len in [2, 4, 8, 16, 32, 64, 128] {
            for block in f.chunks_exact_mut(2 * len) {
                let zeta = self.zetas[i];
                i -= 1;
                let (low, high) = block.split_at_mut(len);
                for (a, b) in low.iter_mut().zip(high) {
                    let (x, y) = (u32::from(*a), u32::from(*b));
                    *a = once(x + y);
                    *b = reduce(zeta * u32::from(once(y + Q - x)));
                }
            }
        }
        f.map(|x| reduce(u32::from(x) * 3303))
    }
    /// Algorithms 11 and 12.
    fn multiply(&self, f: &Poly, g: &Poly) -> Poly {
        let mut out = [0; 256];
        for (i, pair) in out.chunks_exact_mut(2).enumerate() {
            let [a0, a1] = [f[2 * i], f[2 * i + 1]].map(u32::from);
            let [b0, b1] = [g[2 * i], g[2 * i + 1]].map(u32::from);
            let last = u32::from(reduce(a1 * b1));
            pair[0] = reduce(a0 * b0 + last * self.odd[i]);
            pair[1] = reduce(a0 * b1 + a1 * b0);
        }
        out
    }
    /// The sum of the products of two vectors.
    fn dot<'a>(&self, a: impl Iterator<Item = &'a Poly>, b: &[Poly]) -> Poly {
        a.zip(b)
            .fold([0; 256], |sum, (a, b)| plus(&sum, &self.multiply(a, b)))
    }
}

/// Algorithm 5: the lowest `d` bits of each number.
fn encode(d: usize, f: &Poly, out: &mut Vec<u8>) {
    let (mut waiting, mut bits) = (0u32, 0);
    for x in f {
        waiting |= u32::from(*x) << bits;
        bits += d;
        while bits >= 8 {
            out.push(waiting as u8);
            waiting >>= 8;
            bits -= 8;
        }
    }
}
/// Algorithm 6, without the last step for 12 bits.
fn decode(d: usize, bytes: &[u8]) -> Poly {
    let (mut waiting, mut bits) = (0u32, 0);
    let mut bytes = bytes.iter();
    std::array::from_fn(|_| {
        while bits < d {
            waiting |= u32::from(*bytes.next().unwrap_or(&0)) << bits;
            bits += 8;
        }
        let x = waiting & ((1 << d) - 1);
        waiting >>= d;
        bits -= d;
        x as u16
    })
}
/// The rounding of section 4.2.1, to `d` bits and back.
fn compress(d: usize, f: &Poly) -> Poly {
    f.map(|x| {
        // The quotient of (2^d x + q/2) and q, for every x below q and d up to 11.
        let x = (u64::from(x) << d) + u64::from(Q / 2);
        ((x * 330_282_857) >> 40) as u16 & ((1 << d) - 1)
    })
}
fn decompress(d: usize, f: &Poly) -> Poly {
    f.map(|x| ((u32::from(x) * Q + (1 << (d - 1))) >> d) as u16)
}

/// Algorithm 7: an element of the matrix, which is public.
fn uniform(seed: &[u8; 32], column: usize, row: usize) -> Poly {
    let mut stream = Shake::of(128, seed);
    stream.update(&[column as u8, row as u8]);
    let mut out = [0; 256];
    let mut found = 0;
    // As much as the function gives at once.
    let mut bytes = [0; 168];
    while found < 256 {
        stream.read(&mut bytes);
        for part in bytes.as_chunks::<3>().0 {
            let [a, b, c] = part.map(u16::from);
            for x in [a | (b & 15) << 8, b >> 4 | c << 4] {
                if u32::from(x) < Q && found < 256 {
                    out[found] = x;
                    found += 1;
                }
            }
        }
    }
    out
}
/// Algorithm 8 on the bytes of the function PRF.
fn small(eta: usize, seed: &[u8; 32], number: usize) -> Poly {
    let mut stream = Shake::of(256, seed);
    stream.update(&[number as u8]);
    let mut bytes = vec![0; 64 * eta];
    stream.read(&mut bytes);
    let mut bits = bytes.iter().flat_map(|b| (0..8).map(move |i| b >> i & 1));
    std::array::from_fn(|_| {
        let mut sum = || (0..eta).fold(0, |n, _| n + u32::from(bits.next().unwrap_or(0)));
        let (x, y) = (sum(), sum());
        once(x + Q - y)
    })
}

fn sha3(bits: usize, parts: &[&[u8]]) -> Vec<u8> {
    let mut own = bu_hash::new("sha3", Some(bits)).unwrap();
    parts.iter().for_each(|part| own.update(part));
    own.finish()
}
/// The function G, whose two halves have uses of their own.
fn halves(parts: &[&[u8]]) -> ([u8; 32], [u8; 32]) {
    let both = sha3(512, parts);
    let half = |at: usize| std::array::from_fn(|i| both[at + i]);
    (half(0), half(32))
}

/// Algorithm 14.
fn encrypt(size: Size, key: &[u8], message: &[u8; 32], seed: &[u8; 32]) -> Vec<u8> {
    let tables = &TABLES;
    let (raw, rho) = key.split_at(384 * size.rank);
    let rho: [u8; 32] = std::array::from_fn(|i| rho[i]);
    let t: Vec<Poly> = raw.chunks_exact(384).map(|raw| decode(12, raw)).collect();
    let rank = size.rank;
    let y: Vec<Poly> = (0..rank)
        .map(|i| tables.ntt(small(size.eta, seed, i)))
        .collect();
    let mut out = Vec::new();
    for i in 0..rank {
        let column: Vec<Poly> = (0..rank).map(|j| uniform(&rho, i, j)).collect();
        let u = tables.back(tables.dot(column.iter(), &y));
        let u = plus(&u, &small(2, seed, rank + i));
        encode(size.du, &compress(size.du, &u), &mut out);
    }
    let v = tables.back(tables.dot(t.iter(), &y));
    let v = plus(&v, &small(2, seed, 2 * rank));
    let v = plus(&v, &decompress(1, &decode(1, message)));
    encode(size.dv, &compress(size.dv, &v), &mut out);
    out
}

/// The bytes of a public key, and of a private one as the standard has it.
pub fn public(rank: usize) -> usize {
    Size::new(rank).public()
}
pub fn private(rank: usize) -> usize {
    384 * rank + public(rank) + 64
}

/// A private key.
pub struct Private {
    size: Size,
    /// What it is made from, unless it came without it.
    seed: Option<[u8; 64]>,
    /// The parts that the standard keeps: s, the public key, its hash, and the last field.
    whole: Vec<u8>,
    /// The vector s of the scheme below, transformed.
    secret: Vec<Poly>,
    public: Vec<u8>,
    /// What answers for a ciphertext that is no good.
    reject: [u8; 32],
}
impl Drop for Private {
    fn drop(&mut self) {
        if let Some(own) = &mut self.seed {
            bu_sys::wipe(own);
        }
        bu_sys::wipe(&mut self.whole);
        self.secret.iter_mut().for_each(|own| bu_sys::wipe(own));
        bu_sys::wipe(&mut self.reject);
    }
}
impl Private {
    /// Algorithms 13 and 16.
    pub fn new(rank: usize, seed: &[u8; 64]) -> Self {
        let size = Size::new(rank);
        let tables = &TABLES;
        let (d, z) = seed.split_at(32);
        let (rho, sigma) = halves(&[d, &[rank as u8]]);
        let part = |i| tables.ntt(small(size.eta, &sigma, i));
        let secret: Vec<Poly> = (0..rank).map(part).collect();
        let mut public = Vec::new();
        for i in 0..rank {
            let row: Vec<Poly> = (0..rank).map(|j| uniform(&rho, j, i)).collect();
            let t = plus(&tables.dot(row.iter(), &secret), &part(rank + i));
            encode(12, &t, &mut public);
        }
        public.extend(rho);
        let mut whole = Vec::with_capacity(private(rank));
        secret.iter().for_each(|own| encode(12, own, &mut whole));
        whole.extend_from_slice(&public);
        whole.extend(sha3(256, &[&public]));
        whole.extend_from_slice(z);
        Self {
            size,
            seed: Some(*seed),
            whole,
            secret,
            public,
            reject: std::array::from_fn(|i| z[i]),
        }
    }
    /// A key in the form of the standard. None if its parts are not those of one key: the hash is
    /// not that of the public key (section 7.3), or t is not A s and a small vector.
    pub fn whole(rank: usize, raw: &[u8]) -> Option<Self> {
        let size = Size::new(rank);
        if raw.len() != private(rank) {
            return None;
        }
        let vector = |raw: &[u8]| -> Vec<Poly> {
            let own = raw[..384 * rank].chunks_exact(384);
            own.map(|raw| decode(12, raw)).collect()
        };
        let (first, rest) = raw.split_at(384 * rank);
        let (public, rest) = rest.split_at(size.public());
        let (hash, z) = rest.split_at(32);
        let (secret, t) = (vector(first), vector(public));
        let below = |own: &[Poly]| own.iter().flatten().all(|x| u32::from(*x) < Q);
        if !ct_eq(&sha3(256, &[public]), hash) || !below(&secret) || !below(&t) {
            return None;
        }
        let rho = public[384 * rank..].try_into().ok()?;
        let near = (0..rank).all(|i| {
            let row: Vec<Poly> = (0..rank).map(|j| uniform(&rho, j, i)).collect();
            let rest = minus(&t[i], &TABLES.dot(row.iter(), &secret));
            let near = |x: u16| (x as usize) <= size.eta || (x as usize) >= Q as usize - size.eta;
            TABLES.back(rest).into_iter().all(near)
        });
        near.then(|| Self {
            size,
            seed: None,
            whole: raw.to_vec(),
            secret,
            public: public.to_vec(),
            reject: std::array::from_fn(|i| z[i]),
        })
    }
    pub fn rank(&self) -> usize {
        self.size.rank
    }
    pub fn seed(&self) -> Option<&[u8; 64]> {
        self.seed.as_ref()
    }
    /// The private key as the standard has it.
    pub fn bytes(&self) -> &[u8] {
        &self.whole
    }
    pub fn public(&self) -> &[u8] {
        &self.public
    }
    /// The bytes of a ciphertext.
    pub fn size(&self) -> usize {
        self.size.ciphertext()
    }
    /// Algorithms 15 and 18. None for a ciphertext of another size.
    pub fn open(&self, ciphertext: &[u8]) -> Option<[u8; 32]> {
        let size = self.size;
        if ciphertext.len() != self.size() {
            return None;
        }
        let tables = &TABLES;
        let (first, last) = ciphertext.split_at(32 * size.du * size.rank);
        let u: Vec<Poly> = first
            .chunks_exact(32 * size.du)
            .map(|raw| tables.ntt(decompress(size.du, &decode(size.du, raw))))
            .collect();
        let v = decompress(size.dv, &decode(size.dv, last));
        let w = minus(&v, &tables.back(tables.dot(self.secret.iter(), &u)));
        let mut message = Vec::new();
        encode(1, &compress(1, &w), &mut message);
        let message: [u8; 32] = std::array::from_fn(|i| message[i]);
        let (shared, seed) = halves(&[&message, &self.whole[self.whole.len() - 64..][..32]]);
        let mut other = [0; 32];
        let mut stream = Shake::of(256, &self.reject);
        stream.update(ciphertext);
        stream.read(&mut other);
        let same = ct_eq(ciphertext, &encrypt(size, &self.public, &message, &seed));
        let mask = std::hint::black_box(u8::from(same).wrapping_neg());
        Some(std::array::from_fn(|i| {
            other[i] ^ ((shared[i] ^ other[i]) & mask)
        }))
    }
}
/// Whether a public key has the size of its kind, and numbers below q (section 7.2).
pub fn is_sound(rank: usize, public: &[u8]) -> bool {
    let fits = |raw: &[u8]| decode(12, raw).iter().all(|x| u32::from(*x) < Q);
    public.len() == self::public(rank) && public[..384 * rank].chunks_exact(384).all(fits)
}
/// Algorithms 17 and 20: a secret for the owner of a public key, and its
/// ciphertext. None for a key that is no good.
pub fn seal(rank: usize, public: &[u8], message: &[u8; 32]) -> Option<([u8; 32], Vec<u8>)> {
    let size = Size::new(rank);
    let good = is_sound(rank, public);
    let (shared, seed) = halves(&[message, &sha3(256, &[public])]);
    good.then(|| (shared, encrypt(size, public, message, &seed)))
}

/// The vectors of NIST's ACVP-Server for FIPS 203, the first of each kind.
#[test]
fn vectors_of_nist() {
    let hex = |s: &str| -> Vec<u8> {
        let byte = |i| u8::from_str_radix(&s[i..i + 2], 16).unwrap();
        (0..s.len()).step_by(2).map(byte).collect()
    };
    for (rank, seed, hash) in [
        (
            2,
            "65c47c5081a788044013aebd3f969bb255f31333e028c5ea76aeb049ba086a67f79e9f443ea5c7a8e687ab79cf36ac521f40b777bb09730508baf649506e8cec",
            "0111e18260fb793ecf34f8475acc1d27bdb25a2efe48f1ef560f3b219b4de3f1",
        ),
        (
            3,
            "662f991d44c84d2580dd89393968ec2ddd33b905195c3596ec5293cd714f78cbc843f5583d31b7593c28859da3a127764d124352b6a7cc5b87d74ffc22894e05",
            "1d36fae0368a910719b0a7f18524d0c4d4bad9f531a6b83d1b61ad2c37e1b165",
        ),
        (
            4,
            "7c8871d318c2c067887104c7e51c86d10f91ce1ebbfdc1c05584468e878d1114ef0634e59c78932b723a17fd4053a08b61ceaa9abef3b2b16e0d4babee33a2a0",
            "0dd1df69dfe2385da4c63d10126fac981f52e36658bdc95e1c718c6a34294fc7",
        ),
    ] {
        let seed: [u8; 64] = hex(seed).try_into().unwrap();
        let key = Private::new(rank, &seed);
        assert_eq!(super::hash(256, key.public()), hex(hash));
        let (shared, mut sealed) = seal(rank, key.public(), &[9; 32]).unwrap();
        assert_eq!(key.open(&sealed), Some(shared));
        sealed[7] ^= 1;
        assert_ne!(key.open(&sealed), Some(shared));
        assert_eq!(key.open(&sealed[1..]), None);
        let mut public = key.public().to_vec();
        public[1] = 255;
        public[0] = 255;
        assert_eq!(seal(rank, &public, &[9; 32]), None);
    }
    let text = include_str!("../tests/data/mlkem768.txt");
    let lines = text.lines().filter(|line| !line.starts_with('#'));
    let lines: Vec<Vec<u8>> = lines.map(hex).collect();
    let [public, message, hash, shared, private, changed, other] = &lines[..] else {
        panic!("the file has seven values");
    };
    let message = message[..].try_into().unwrap();
    let (own, sealed) = seal(3, public, &message).unwrap();
    assert_eq!(
        (&own[..], super::hash(256, &sealed)),
        (&shared[..], hash.clone())
    );
    let key = Private::whole(3, private).unwrap();
    assert_eq!(key.open(changed).unwrap()[..], other[..]);
}
#[test]
fn arithmetic() {
    for x in (0..1 << 26)
        .step_by(997)
        .chain([Q - 1, Q, 3 * Q - 1, (1 << 26) - 1])
    {
        assert_eq!(u32::from(reduce(x)), x % Q);
    }
    for d in [1, 4, 5, 10, 11] {
        for x in 0..Q as u16 {
            let want = ((u32::from(x) << d) + Q / 2) / Q % (1 << d);
            assert_eq!(u32::from(compress(d, &[x; 256])[9]), want);
        }
    }
}
