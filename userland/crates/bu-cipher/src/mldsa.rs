//! ML-DSA (FIPS 204): signatures that a quantum computer does not forge. The time does not depend on
//! secrets, but for the number of turns of the signing loop (section 6.2), which are independent of
//! the key: multiplications stand for divisions, and no secret chooses a branch or an index.
use super::ct_eq;
use bu_hash::Shake;

const Q: u32 = 8_380_417;
/// The bits that the public key leaves out of each number.
const DROPPED: u32 = 13;
/// Numbers below q.
type Poly = [u32; 256];

/// The parameter sets of section 4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    MlDsa44,
    MlDsa65,
    MlDsa87,
}
impl Kind {
    pub const ALL: [Self; 3] = [Self::MlDsa44, Self::MlDsa65, Self::MlDsa87];
    /// The object identifier (RFC 9881 section 2).
    pub fn oid(self) -> &'static [u8] {
        match self {
            Self::MlDsa44 => b"\x60\x86\x48\x01\x65\x03\x04\x03\x11",
            Self::MlDsa65 => b"\x60\x86\x48\x01\x65\x03\x04\x03\x12",
            Self::MlDsa87 => b"\x60\x86\x48\x01\x65\x03\x04\x03\x13",
        }
    }
    pub fn of(oid: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|own| own.oid() == oid)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::MlDsa44 => "ML-DSA-44",
            Self::MlDsa65 => "ML-DSA-65",
            Self::MlDsa87 => "ML-DSA-87",
        }
    }
    /// The bits of a cipher that is as strong.
    pub fn strength(self) -> usize {
        match self {
            Self::MlDsa44 => 128,
            Self::MlDsa65 => 192,
            Self::MlDsa87 => 256,
        }
    }
    fn size(self) -> Size {
        match self {
            Self::MlDsa44 => Size {
                rows: 4,
                columns: 4,
                eta: 2,
                ones: 39,
                gamma1: 17,
                gamma2: (Q - 1) / 88,
                hints: 80,
                hash: 32,
            },
            Self::MlDsa65 => Size {
                rows: 6,
                columns: 5,
                eta: 4,
                ones: 49,
                gamma1: 19,
                gamma2: (Q - 1) / 32,
                hints: 55,
                hash: 48,
            },
            Self::MlDsa87 => Size {
                rows: 8,
                columns: 7,
                eta: 2,
                ones: 60,
                gamma1: 19,
                gamma2: (Q - 1) / 32,
                hints: 75,
                hash: 64,
            },
        }
    }
    /// The bytes of a public key, of a private one as the standard has it, and of a signature.
    pub fn public(self) -> usize {
        32 + 320 * self.size().rows
    }
    pub fn private(self) -> usize {
        let own = self.size();
        128 + 32 * ((own.rows + own.columns) * own.small_bits() + 13 * own.rows)
    }
    pub fn signature(self) -> usize {
        let own = self.size();
        own.hash + own.columns * 32 * (1 + own.gamma1) + own.hints + own.rows
    }
}
#[derive(Clone, Copy)]
struct Size {
    rows: usize,
    columns: usize,
    eta: u32,
    /// How many numbers of the challenge are not zero.
    ones: usize,
    /// The logarithm of gamma 1.
    gamma1: usize,
    gamma2: u32,
    hints: usize,
    /// The bytes of the hash of the commitment.
    hash: usize,
}
impl Size {
    fn beta(self) -> u32 {
        self.ones as u32 * self.eta
    }
    /// The bits of a number of the private vectors.
    fn small_bits(self) -> usize {
        if self.eta == 2 {
            3
        } else {
            4
        }
    }
    /// The bits of the upper part of a number.
    fn upper_bits(self) -> usize {
        if self.gamma2 == (Q - 1) / 88 {
            6
        } else {
            4
        }
    }
}

/// The inverse of -q modulo 2^32.
const INVERSE: u32 = {
    let mut own: u32 = 1;
    let mut i = 0;
    while i < 5 {
        own = own.wrapping_mul(2u32.wrapping_sub(Q.wrapping_mul(own)));
        i += 1;
    }
    own.wrapping_neg()
};
/// A number below 2q modulo q.
const fn once(x: u32) -> u32 {
    let less = x.wrapping_sub(Q);
    less.wrapping_add(Q & (less >> 31).wrapping_neg())
}
/// a / 2^32 modulo q, for a below 2^32 q (appendix A).
const fn reduce(a: u64) -> u32 {
    let turns = (a as u32).wrapping_mul(INVERSE);
    once(((a + turns as u64 * Q as u64) >> 32) as u32)
}
/// The product over 2^32.
const fn times(a: u32, b: u32) -> u32 {
    reduce(a as u64 * b as u64)
}
const fn power(mut base: u64, mut exponent: u32) -> u64 {
    let q = Q as u64;
    let mut own = 1;
    while exponent > 0 {
        if exponent & 1 == 1 {
            own = own * base % q;
        }
        base = base * base % q;
        exponent >>= 1;
    }
    own
}
/// The powers of 1753 in the order of section 7.5, times 2^32.
static ZETAS: [u32; 256] = {
    let mut own = [0; 256];
    let mut i = 0;
    while i < 256 {
        let zeta = power(1753, (i as u8).reverse_bits() as u32);
        own[i] = ((zeta << 32) % Q as u64) as u32;
        i += 1;
    }
    own
};
/// 2^64 modulo q, which takes a number to its form times 2^32.
const TWICE: u32 = ((((1u64 << 32) % Q as u64) << 32) % Q as u64) as u32;
/// 2^64 / 256 modulo q: the last step of the way back, which makes up for one division by 2^32.
const LAST: u32 = ((TWICE as u64 * power(256, Q - 2)) % Q as u64) as u32;

/// Algorithm 41.
fn ntt(mut w: Poly) -> Poly {
    let mut m = 0;
    for len in [128, 64, 32, 16, 8, 4, 2, 1] {
        for block in w.chunks_exact_mut(2 * len) {
            m += 1;
            let zeta = ZETAS[m];
            let (low, high) = block.split_at_mut(len);
            for (a, b) in low.iter_mut().zip(high) {
                let t = times(zeta, *b);
                *b = once(*a + Q - t);
                *a = once(*a + t);
            }
        }
    }
    w
}
/// Algorithm 42, of a sum of products, each of which `times` has divided by 2^32.
fn back(mut w: Poly) -> Poly {
    let mut m = 256;
    for len in [1, 2, 4, 8, 16, 32, 64, 128] {
        for block in w.chunks_exact_mut(2 * len) {
            m -= 1;
            let zeta = Q - ZETAS[m];
            let (low, high) = block.split_at_mut(len);
            for (a, b) in low.iter_mut().zip(high) {
                let (x, y) = (*a, *b);
                *a = once(x + y);
                *b = times(zeta, once(x + Q - y));
            }
        }
    }
    w.map(|x| times(x, LAST))
}
fn plus(a: &Poly, b: &Poly) -> Poly {
    std::array::from_fn(|i| once(a[i] + b[i]))
}
fn minus(a: &Poly, b: &Poly) -> Poly {
    std::array::from_fn(|i| once(a[i] + Q - b[i]))
}
fn product(a: &Poly, b: &Poly) -> Poly {
    std::array::from_fn(|i| times(a[i], b[i]))
}
/// The product of a row and a vector.
fn dot(row: &[Poly], vector: &[Poly]) -> Poly {
    let mut sums = [0u64; 256];
    // Seven products of numbers below q stay under 2^32 q.
    for (a, b) in row.iter().zip(vector) {
        for (sum, (a, b)) in sums.iter_mut().zip(a.iter().zip(b)) {
            *sum += u64::from(*a) * u64::from(*b);
        }
    }
    sums.map(reduce)
}
/// How far a number is from zero, both ways around.
fn distance(x: u32) -> u32 {
    let other = Q - x;
    let less = (x.wrapping_sub(other) >> 31).wrapping_neg();
    x & less | other & !less
}
/// The longest distance in a vector.
fn norm(own: &[Poly]) -> u32 {
    let all = own.iter().flatten().map(|x| distance(*x));
    all.fold(0, |most, x| {
        let more = (most.wrapping_sub(x) >> 31).wrapping_neg();
        x & more | most & !more
    })
}

/// Algorithm 35.
fn halves(x: u32) -> (u32, u32) {
    let upper = (x + (1 << (DROPPED - 1)) - 1) >> DROPPED;
    (upper, once(x + Q - (upper << DROPPED)))
}
/// Algorithm 36. The lower part is a number modulo q.
fn parts(x: u32, gamma2: u32) -> (u32, u32) {
    let alpha = 2 * gamma2;
    // The quotient is right for every number below 2^24: a multiplication by 2^48 / alpha, rounded
    // up, stands for the division.
    let whole = if gamma2 == (Q - 1) / 88 {
        const { (1u64 << 48).div_ceil(2 * (Q as u64 - 1) / 88) }
    } else {
        const { (1u64 << 48).div_ceil(2 * (Q as u64 - 1) / 32) }
    };
    let upper = ((u64::from(x + gamma2 - 1) * whole) >> 48) as u32;
    let lower = once(x + Q - upper * alpha);
    // The last upper part is the first one again, and the lower part, one less, is then the same
    // number modulo q.
    let most = (Q - 1) / alpha;
    let last = ((upper ^ most).wrapping_sub(1) >> 31).wrapping_neg();
    (upper & !last, lower ^ (lower ^ once(x)) & last)
}
fn upper(own: &Poly, gamma2: u32) -> Poly {
    own.map(|x| parts(x, gamma2).0)
}

/// Numbers of `bits` each, the lowest first (algorithms 16 and 17).
fn pack(bits: usize, own: impl Iterator<Item = u32>, out: &mut Vec<u8>) {
    let (mut waiting, mut held) = (0u64, 0);
    for x in own {
        waiting |= u64::from(x) << held;
        held += bits;
        while held >= 8 {
            out.push(waiting as u8);
            waiting >>= 8;
            held -= 8;
        }
    }
}
fn unpack(bits: usize, raw: &[u8]) -> Poly {
    let (mut waiting, mut held) = (0u64, 0);
    let mut raw = raw.iter();
    std::array::from_fn(|_| {
        while held < bits {
            waiting |= u64::from(*raw.next().unwrap_or(&0)) << held;
            held += 8;
        }
        let x = waiting as u32 & ((1 << bits) - 1);
        waiting >>= bits;
        held -= bits;
        x
    })
}
/// Those of `most` less each number, for numbers around zero.
fn pack_from(bits: usize, most: u32, own: &Poly, out: &mut Vec<u8>) {
    pack(bits, own.iter().map(|x| once(most + Q - x)), out);
}
fn unpack_from(bits: usize, most: u32, raw: &[u8]) -> Poly {
    unpack(bits, raw).map(|x| once(most + Q - x))
}

/// The function H.
fn hash(parts: &[&[u8]], out: &mut [u8]) {
    let mut own = Shake::new(256);
    parts.iter().for_each(|part| own.update(part));
    own.read(out);
}
/// Algorithm 29. The place of a one is no secret, as the challenge is part of the signature.
fn challenge(seed: &[u8], ones: usize) -> Poly {
    let mut stream = Shake::of(256, seed);
    let mut signs = [0; 8];
    stream.read(&mut signs);
    let mut signs = u64::from_le_bytes(signs);
    let mut own = [0; 256];
    for i in 256 - ones..256 {
        let mut at = [0];
        loop {
            stream.read(&mut at);
            if usize::from(at[0]) <= i {
                break;
            }
        }
        let at = usize::from(at[0]);
        own[i] = own[at];
        own[at] = if signs & 1 == 1 { Q - 1 } else { 1 };
        signs >>= 1;
    }
    own
}
/// Algorithm 30: an element of the matrix, which is public.
fn uniform(seed: &[u8], column: usize, row: usize) -> Poly {
    let mut stream = Shake::of(128, seed);
    stream.update(&[column as u8, row as u8]);
    let mut out = [0; 256];
    let mut found = 0;
    let mut bytes = [0; 168];
    while found < 256 {
        stream.read(&mut bytes);
        for &[a, b, c] in bytes.as_chunks::<3>().0 {
            let x = u32::from_le_bytes([a, b, c & 127, 0]);
            if x < Q && found < 256 {
                out[found] = x;
                found += 1;
            }
        }
    }
    out
}
/// Algorithm 32.
fn matrix(size: Size, seed: &[u8]) -> Vec<Vec<Poly>> {
    let row = |r| (0..size.columns).map(|s| uniform(seed, s, r)).collect();
    (0..size.rows).map(row).collect()
}
/// Algorithm 31. Which half bytes count is all that the time tells of.
fn small(eta: u32, seed: &[u8], number: usize) -> Poly {
    let mut stream = Shake::of(256, seed);
    stream.update(&(number as u16).to_le_bytes());
    let mut out = [0; 256];
    let mut found = 0;
    let mut bytes = [0; 136];
    while found < 256 {
        stream.read(&mut bytes);
        for half in bytes.iter().flat_map(|b| [b & 15, b >> 4]).map(u32::from) {
            let good = half < if eta == 2 { 15 } else { 9 };
            if good && found < 256 {
                // The remainder of 5 for numbers below 15.
                let rest = if eta == 2 {
                    half - 5 * ((half * 205) >> 10)
                } else {
                    half
                };
                out[found] = once(eta + Q - rest);
                found += 1;
            }
        }
    }
    bu_sys::wipe(&mut bytes);
    out
}

/// A private key.
pub struct Private {
    kind: Kind,
    /// What it is made from, unless it came without it.
    seed: Option<[u8; 32]>,
    /// The parts that the standard keeps, in its form.
    whole: Vec<u8>,
    public: Vec<u8>,
    /// The matrix and the vectors, transformed.
    matrix: Vec<Vec<Poly>>,
    first: Vec<Poly>,
    second: Vec<Poly>,
    lower: Vec<Poly>,
}
fn wipe(own: &mut [Poly]) {
    own.iter_mut().for_each(|own| {
        own.fill(0);
        std::hint::black_box(own);
    });
}
impl Drop for Private {
    fn drop(&mut self) {
        if let Some(own) = &mut self.seed {
            bu_sys::wipe(own);
        }
        bu_sys::wipe(&mut self.whole);
        for own in [&mut self.first, &mut self.second, &mut self.lower] {
            wipe(own);
        }
    }
}
impl Private {
    /// Algorithm 6.
    pub fn new(kind: Kind, seed: &[u8; 32]) -> Self {
        let size = kind.size();
        let mut own = [0; 128];
        hash(&[seed, &[size.rows as u8, size.columns as u8]], &mut own);
        let (rho, rest) = own.split_at(32);
        let (more, key) = rest.split_at(64);
        let part = |i| small(size.eta, more, i);
        let first: Vec<Poly> = (0..size.columns).map(part).collect();
        let second = (size.columns..size.columns + size.rows).map(part).collect();
        let mut made = Self::built(kind, rho, key, first, second);
        made.seed = Some(*seed);
        bu_sys::wipe(&mut own);
        made
    }
    /// The rest of a key with these vectors (algorithms 6 and 24).
    fn built(kind: Kind, rho: &[u8], key: &[u8], first: Vec<Poly>, second: Vec<Poly>) -> Self {
        let size = kind.size();
        let matrix = matrix(size, rho);
        let changed: Vec<Poly> = first.iter().map(|own| ntt(*own)).collect();
        let mut public = rho.to_vec();
        let mut lower = Vec::new();
        for (row, second) in matrix.iter().zip(&second) {
            // `dot` divides by 2^32, and `back` makes up for it.
            let t = plus(&back(dot(row, &changed)), second);
            pack(10, t.iter().map(|x| halves(*x).0), &mut public);
            lower.push(t.map(|x| halves(x).1));
        }
        let mut whole = rho.to_vec();
        whole.extend(key);
        let mut short = [0; 64];
        hash(&[&public], &mut short);
        whole.extend(short);
        for own in first.iter().chain(&second) {
            pack_from(size.small_bits(), size.eta, own, &mut whole);
        }
        for own in &lower {
            pack_from(13, 1 << (DROPPED - 1), own, &mut whole);
        }
        let made = Self {
            kind,
            seed: None,
            whole,
            public,
            matrix,
            first: changed,
            second: second.iter().map(|own| ntt(*own)).collect(),
            lower: lower.iter().map(|own| ntt(*own)).collect(),
        };
        let (mut first, mut second) = (first, second);
        wipe(&mut first);
        wipe(&mut second);
        wipe(&mut lower);
        made
    }
    /// A key in the form of the standard (algorithm 25). None if its parts are not those of one key.
    pub fn whole(kind: Kind, raw: &[u8]) -> Option<Self> {
        let size = kind.size();
        if raw.len() != kind.private() {
            return None;
        }
        let bits = size.small_bits();
        let count = size.columns + size.rows;
        let mut vectors: Vec<Poly> = raw[128..][..32 * bits * count]
            .chunks_exact(32 * bits)
            .map(|raw| unpack_from(bits, size.eta, raw))
            .collect();
        if norm(&vectors) > size.eta {
            return None;
        }
        let second = vectors.split_off(size.columns);
        let own = Self::built(kind, &raw[..32], &raw[32..64], vectors, second);
        ct_eq(&own.whole, raw).then_some(own)
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn seed(&self) -> Option<&[u8; 32]> {
        self.seed.as_ref()
    }
    /// The private key as the standard has it.
    pub fn bytes(&self) -> &[u8] {
        &self.whole
    }
    pub fn public(&self) -> &[u8] {
        &self.public
    }
    /// Algorithm 7 from its sixth step on: sign what `message` stands for. Only a random number
    /// that is all zeros gives the same signature twice.
    pub fn sign(&self, message: &[u8; 64], random: &[u8; 32]) -> Vec<u8> {
        let size = self.kind.size();
        let mut seed = [0; 64];
        hash(&[&self.whole[32..64], random, message], &mut seed);
        let gamma1 = 1 << size.gamma1;
        let mut number = 0u16;
        loop {
            let mask = |r: u16| {
                let mut raw = vec![0; 32 * (size.gamma1 + 1)];
                hash(&[&seed, &number.wrapping_add(r).to_le_bytes()], &mut raw);
                let own = unpack_from(size.gamma1 + 1, gamma1, &raw);
                bu_sys::wipe(&mut raw);
                own
            };
            let mut y: Vec<Poly> = (0..size.columns as u16).map(mask).collect();
            let mut changed: Vec<Poly> = y.iter().map(|own| ntt(*own)).collect();
            let row = |row: &Vec<Poly>| back(dot(row, &changed));
            let mut w: Vec<Poly> = self.matrix.iter().map(row).collect();
            wipe(&mut changed);
            number = number.wrapping_add(size.columns as u16);
            let start = commitment(size, message, w.iter().map(|own| upper(own, size.gamma2)));
            let c = ntt(challenge(&start, size.ones));
            let by = |own: &Poly| back(product(&c, own));
            let z: Vec<Poly> = y
                .iter()
                .zip(&self.first)
                .map(|(y, s)| plus(y, &by(s)))
                .collect();
            for (w, s) in w.iter_mut().zip(&self.second) {
                *w = minus(w, &by(s));
            }
            let lower: Vec<Poly> = w
                .iter()
                .map(|own| own.map(|x| parts(x, size.gamma2).1))
                .collect();
            let far = norm(&z) >= gamma1 - size.beta();
            if far || norm(&lower) >= size.gamma2 - size.beta() {
                wipe(&mut y);
                wipe(&mut w);
                continue;
            }
            // From here on, only what the public key gives as well is left (section 6.2).
            let t: Vec<Poly> = self.lower.iter().map(by).collect();
            let mut hints = vec![0; size.hints + size.rows];
            let mut count = 0;
            for (row, (w, t)) in w.iter().zip(&t).enumerate() {
                let sum = plus(w, t);
                for (i, (sum, w)) in sum.iter().zip(w).enumerate() {
                    if parts(*sum, size.gamma2).0 != parts(*w, size.gamma2).0 {
                        if count < size.hints {
                            hints[count] = i as u8;
                        }
                        count += 1;
                    }
                }
                hints[size.hints + row] = count.min(size.hints) as u8;
            }
            if norm(&t) >= size.gamma2 || count > size.hints {
                continue;
            }
            wipe(&mut y);
            bu_sys::wipe(&mut seed);
            let mut out = start;
            for own in &z {
                pack_from(size.gamma1 + 1, gamma1, own, &mut out);
            }
            out.extend(hints);
            return out;
        }
    }
}
/// The hash of a message and the upper parts of a commitment (algorithm 28).
fn commitment(size: Size, message: &[u8; 64], upper: impl Iterator<Item = Poly>) -> Vec<u8> {
    let mut raw = Vec::new();
    upper.for_each(|own| pack(size.upper_bits(), own.into_iter(), &mut raw));
    let mut out = vec![0; size.hash];
    hash(&[message, &raw], &mut out);
    out
}

/// What of a message a key signs. It takes the message in pieces.
pub struct Message(Shake);
impl Message {
    /// A message for the owner of this public key. What goes ahead of it (section 5.2) has to come
    /// first.
    pub fn new(public: &[u8]) -> Self {
        let mut short = [0; 64];
        hash(&[public], &mut short);
        Self(Shake::of(256, &short))
    }
    pub fn update(&mut self, part: &[u8]) {
        self.0.update(part);
    }
    pub fn end(mut self) -> [u8; 64] {
        let mut out = [0; 64];
        self.0.read(&mut out);
        out
    }
}
/// Algorithm 8 from its eighth step on.
pub fn verify(kind: Kind, public: &[u8], message: &[u8; 64], signature: &[u8]) -> bool {
    let size = kind.size();
    if public.len() != kind.public() || signature.len() != kind.signature() {
        return false;
    }
    let (start, rest) = signature.split_at(size.hash);
    let bits = size.gamma1 + 1;
    let (z, hints) = rest.split_at(32 * bits * size.columns);
    let gamma1 = 1 << size.gamma1;
    let z: Vec<Poly> = z
        .chunks_exact(32 * bits)
        .map(|raw| unpack_from(bits, gamma1, raw))
        .collect();
    let Some(hints) = unpack_hints(size, hints) else {
        return false;
    };
    if norm(&z) >= gamma1 - size.beta() {
        return false;
    }
    let z: Vec<Poly> = z.iter().map(|own| ntt(*own)).collect();
    let c = ntt(challenge(start, size.ones));
    let (rho, t) = public.split_at(32);
    let rows = matrix(size, rho);
    let upper = rows
        .iter()
        .zip(t.chunks_exact(320))
        .zip(&hints)
        .map(|((row, t), hints)| {
            let t = ntt(unpack(10, t).map(|x| x << DROPPED));
            let mut own = back(minus(&dot(row, &z), &product(&c, &t)));
            let most = (Q - 1) / (2 * size.gamma2);
            for (x, hint) in own.iter_mut().zip(hints) {
                let (upper, lower) = parts(*x, size.gamma2);
                *x = match (hint, (1..=size.gamma2).contains(&lower)) {
                    (false, _) => upper,
                    (true, true) => (upper + 1) % most,
                    (true, false) => (upper + most - 1) % most,
                };
            }
            own
        });
    commitment(size, message, upper) == start
}
/// Algorithm 21.
fn unpack_hints(size: Size, raw: &[u8]) -> Option<Vec<[bool; 256]>> {
    let (places, ends) = raw.split_at(size.hints);
    let mut own = vec![[false; 256]; size.rows];
    let mut start = 0;
    for (row, end) in own.iter_mut().zip(ends) {
        let end = usize::from(*end);
        let part = places.get(start..end)?;
        if !part.is_sorted_by(|a, b| a < b) {
            return None;
        }
        part.iter().for_each(|at| row[usize::from(*at)] = true);
        start = end;
    }
    places[start..].iter().all(|b| *b == 0).then_some(own)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(own: &[u8]) -> String {
        own.iter().map(|b| format!("{b:02x}")).collect()
    }
    fn bytes(own: &str) -> Vec<u8> {
        let byte = |i| u8::from_str_radix(&own[i..i + 2], 16).unwrap();
        (0..own.len()).step_by(2).map(byte).collect()
    }
    #[test]
    fn vectors_of_nist() {
        let text = std::env::var("DSA_ALL").map_or_else(
            |_| include_str!("../tests/data/mldsa.txt").to_owned(),
            |path| std::fs::read_to_string(path).unwrap(),
        );
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let parts: Vec<&str> = line.split(' ').collect();
            let kind = Kind::ALL.into_iter().find(|own| own.name() == parts[0]);
            let [message, random, key] = [1, 2, 3].map(|i| bytes(parts[i]));
            let key = Private::whole(kind.unwrap(), &key).unwrap();
            let made = key.sign(
                &message[..].try_into().unwrap(),
                &random.try_into().unwrap(),
            );
            assert_eq!(hex(&crate::hash(256, &made)), parts[4]);
        }
    }
    /// The keys of RFC 9881 appendix C, whose seeds count from 0 to 31.
    #[test]
    fn published_keys() {
        let seed = std::array::from_fn(|i| i as u8);
        for (kind, private, public) in [
            (
                Kind::MlDsa44,
                "04bf6b9f579166a627961dfc5c3bf9717df868db88863856356c4668c8b56b0b",
                "9f107644c1084526af3bc8098680b05499a2325a644e388fb4f970e058d19d46",
            ),
            (
                Kind::MlDsa65,
                "9f1e24f47795fe50040384e3d6183988047170fa2d866406b70fe0a3f8216063",
                "d666806e11cee19a7c989f7445f90dd419cf4d2d51db8c0fdb4c0f0a542238c9",
            ),
            (
                Kind::MlDsa87,
                "764d3e223ed90c07bc91a0ab6ecd170e5c66ffe39f7039298596039a36005435",
                "91dc389cfaa01470b7f66eee45a4ae9026d154817c754dfe22298b3fa241ffcd",
            ),
        ] {
            let own = Private::new(kind, &seed);
            assert_eq!(own.public().len(), kind.public());
            assert_eq!(hex(&crate::hash(256, own.public())), public);
            assert_eq!(hex(&crate::hash(256, own.bytes())), private);
            assert!(Private::whole(kind, own.bytes()).is_some());
            // The hash of the public key, the private vectors, and the lower parts of the public one.
            for at in [70, 129, own.bytes().len() - 9] {
                let mut other = own.bytes().to_vec();
                other[at] ^= 8;
                assert!(Private::whole(kind, &other).is_none(), "{at}");
            }
        }
    }
    #[test]
    fn signatures() {
        for kind in Kind::ALL {
            let own = Private::new(kind, &[7; 32]);
            let whole = Private::whole(kind, own.bytes()).unwrap();
            for i in 0..20u8 {
                let mut message = Message::new(own.public());
                message.update(&[i; 100]);
                let message = message.end();
                let mut made = own.sign(&message, &[i; 32]);
                assert_eq!(made, whole.sign(&message, &[i; 32]));
                assert!(verify(kind, own.public(), &message, &made));
                assert!(!verify(kind, own.public(), &[i; 64], &made));
                // Damage in the hash, in the numbers, and in the hints.
                let at = usize::from(i) * (made.len() - 1) / 19;
                made[at] ^= 1 << (i % 8);
                assert!(!verify(kind, own.public(), &message, &made), "{at}");
                assert!(!verify(kind, own.public(), &message, &made[1..]));
            }
        }
    }
}
