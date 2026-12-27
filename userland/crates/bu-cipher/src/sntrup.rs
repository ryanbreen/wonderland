//! Streamlined NTRU Prime with the parameters sntrup761, from "NTRU Prime: round 3" (Bernstein
//! and others, October 2020), whose sections the comments name. No secret chooses a branch, an
//! index, or the time of a step.
use super::{ct_eq, hash};
use std::{hint::black_box, io};

const P: usize = 761;
const Q: i32 = 4591;
/// The coefficients of a short element that are not 0.
const W: usize = 286;
/// The bytes of a small element, of a public key, and of a ciphertext with its confirmation.
const SMALL: usize = P.div_ceil(4);
pub const PUBLIC: usize = 1158;
pub const SEALED: usize = 1039;

/// An element of a ring, with the coefficient of x^0 first. Each one is between -(q-1)/2 and
/// (q-1)/2, or it is -1, 0, or 1.
type Poly = [i32; P];

/// A number modulo q, nearest to 0. It is right for all below 2^25.
fn field(x: i32) -> i32 {
    // 2^40 / q.
    const PART: i64 = 239_492_840;
    let times = (i64::from(x) * PART + (1 << 39)) >> 40;
    x - times as i32 * Q
}
/// A number modulo 3, nearest to 0. It is right for all below 2^12.
fn three(x: i32) -> i32 {
    // 2^18 / 3.
    const PART: i32 = 87_381;
    x - ((x * PART + (1 << 17)) >> 18) * 3
}
/// The product of two elements modulo x^p - x - 1. One of them is small.
fn multiply(a: &Poly, b: &Poly, reduce: impl Fn(i32) -> i32) -> Poly {
    let mut long = [0; 2 * P - 1];
    for (i, x) in a.iter().enumerate() {
        for (sum, y) in long[i..i + P].iter_mut().zip(b) {
            *sum += x * y;
        }
    }
    // x^p is x + 1.
    let (low, high) = long.split_at_mut(P);
    for (i, x) in high.iter().enumerate() {
        low[i] += x;
        low[i + 1] += x;
    }
    std::array::from_fn(|i| reduce(low[i]))
}
/// 1 / f, by the division steps of "Fast constant-time gcd computation and modular inversion"
/// (Bernstein and Yang, 2019). None when there is no such element.
fn inverse(of: &Poly, reduce: impl Fn(i32) -> i32, invert: impl Fn(i32) -> i32) -> Option<Poly> {
    // Both are upside down, so that the leading coefficients are at the start. f is x^p - x - 1.
    let mut f = [0; P + 1];
    (f[0], f[P - 1], f[P]) = (1, -1, -1);
    let mut g = [0; P + 1];
    for (to, from) in g.iter_mut().zip(of.iter().rev()) {
        *to = *from;
    }
    let (mut v, mut r) = ([0; P + 1], [0; P + 1]);
    r[0] = 1;
    let mut delta = 1i32;
    for _ in 0..2 * P - 1 {
        v.copy_within(..P, 1);
        v[0] = 0;
        // All ones when delta is above 0 and g has a leading coefficient.
        let swap = black_box((-delta >> 31) & (-(g[0] * g[0]) >> 31));
        delta = (delta ^ swap.wrapping_mul(2) & (delta ^ -delta)) + 1;
        let both = |a: &mut [i32; P + 1], b: &mut [i32; P + 1]| {
            for (a, b) in a.iter_mut().zip(b) {
                let change = swap & (*a ^ *b);
                *a ^= change;
                *b ^= change;
            }
        };
        both(&mut f, &mut g);
        both(&mut v, &mut r);
        let (top, other) = (f[0], g[0]);
        for (g, f) in g.iter_mut().zip(&f) {
            *g = reduce(top * *g - other * f);
        }
        for (r, v) in r.iter_mut().zip(&v) {
            *r = reduce(top * *r - other * v);
        }
        g.copy_within(1.., 0);
        g[P] = 0;
    }
    let scale = invert(f[0]);
    (delta == 0).then(|| std::array::from_fn(|i| reduce(scale * v[P - 1 - i])))
}
/// 1 / x modulo q: x to the power of q - 2.
fn invert(x: i32) -> i32 {
    let mut out = 1;
    for bit in (0..13).rev() {
        out = field(out * out);
        if (Q - 2) >> bit & 1 == 1 {
            out = field(out * x);
        }
    }
    out
}

/// The nearest multiples of 3, which is all the noise that a ciphertext has (section 2.1).
fn round(a: &Poly) -> Poly {
    a.map(|x| x - three(x))
}
/// Section 3.1: pairs of numbers become one, until one is left. All numbers are below `each`, or
/// the second value for the last one.
fn encode(mut numbers: Vec<u32>, mut each: u32, out: &mut Vec<u8>) {
    let mut last = each;
    loop {
        let odd = numbers.len() % 2 == 1;
        if let [one] = numbers[..] {
            let (mut one, mut most) = (one, last);
            while most > 1 {
                out.push(one as u8);
                (one, most) = (one >> 8, most.div_ceil(256));
            }
            return;
        }
        let pairs = numbers.len() / 2;
        let (mut next, mut whole) = (Vec::with_capacity(pairs + 1), each * each);
        for (at, pair) in numbers.chunks_exact(2).enumerate() {
            let mut one = pair[0] + each * pair[1];
            whole = match at + 1 == pairs && !odd {
                true => each * last,
                false => each * each,
            };
            while whole >= LIMIT {
                out.push(one as u8);
                (one, whole) = (one >> 8, whole.div_ceil(256));
            }
            next.push(one);
        }
        if odd {
            next.extend(numbers.last());
        } else {
            last = whole;
        }
        each = reduced(each * each);
        numbers = next;
    }
}
const LIMIT: u32 = 16384;
fn reduced(mut most: u32) -> u32 {
    while most >= LIMIT {
        most = most.div_ceil(256);
    }
    most
}
/// The other way. The numbers are public.
fn decode(bytes: &[u8], count: usize, each: u32, last: u32) -> Vec<u32> {
    let byte = |at: usize| u32::from(bytes.get(at).copied().unwrap_or(0));
    if count == 1 {
        let most = if last > 256 { 2 } else { usize::from(last > 1) };
        return vec![(0..most).map(|at| byte(at) << (8 * at)).sum::<u32>() % last];
    }
    let (pairs, odd) = (count / 2, count % 2 == 1);
    let mut at = 0;
    let mut low = Vec::with_capacity(pairs);
    for pair in 0..pairs {
        let mut most = match pair + 1 == pairs && !odd {
            true => each * last,
            false => each * each,
        };
        let (mut part, mut scale) = (0, 1);
        while most >= LIMIT {
            part += byte(at) * scale;
            (scale, at, most) = (scale * 256, at + 1, most.div_ceil(256));
        }
        low.push((part, scale));
    }
    let end = if odd { last } else { reduced(each * last) };
    let above = decode(
        bytes.get(at..).unwrap_or_default(),
        pairs + usize::from(odd),
        reduced(each * each),
        end,
    );
    let mut out = Vec::with_capacity(count);
    for (pair, (part, scale)) in low.into_iter().enumerate() {
        let one = part + scale * above[pair];
        let second = if pair + 1 == pairs && !odd {
            last
        } else {
            each
        };
        out.extend([one % each, one / each % second]);
    }
    if odd {
        out.extend(above.last());
    }
    out
}
/// A public key: numbers modulo q.
fn encode_field(a: &Poly) -> Vec<u8> {
    let mut out = Vec::with_capacity(PUBLIC);
    encode(a.map(|x| (x + Q / 2) as u32).to_vec(), Q as u32, &mut out);
    out
}
fn decode_field(bytes: &[u8]) -> Poly {
    let all = decode(bytes, P, Q as u32, Q as u32);
    std::array::from_fn(|i| all[i] as i32 - Q / 2)
}
/// A ciphertext: multiples of 3, of which there are (q-1)/3 + 1.
const ROUNDED: u32 = (Q as u32 - 1) / 3 + 1;
fn encode_rounded(a: &Poly) -> Vec<u8> {
    let mut out = Vec::with_capacity(SEALED);
    // A multiplication stands for the division by 3.
    let all = a.map(|x| ((x + Q / 2) as u32 * 43_691) >> 17);
    encode(all.to_vec(), ROUNDED, &mut out);
    out
}
fn decode_rounded(bytes: &[u8]) -> Poly {
    let all = decode(bytes, P, ROUNDED, ROUNDED);
    std::array::from_fn(|i| 3 * all[i] as i32 - Q / 2)
}
/// A small element: two bits for each number.
fn encode_small(a: &Poly) -> [u8; SMALL] {
    let mut out = [0; SMALL];
    for (i, x) in a.iter().enumerate() {
        out[i / 4] |= ((x + 1) as u8) << (2 * (i % 4));
    }
    out
}

/// Fresh random numbers of 32 bits, one for each coefficient.
fn numbers() -> io::Result<[u32; P]> {
    let bytes = super::random::<{ 4 * P }>()?;
    let word = |i: usize| std::array::from_fn(|at| bytes[4 * i + at]);
    Ok(std::array::from_fn(|i| u32::from_le_bytes(word(i))))
}
/// A random small element.
fn small() -> io::Result<Poly> {
    Ok(numbers()?.map(|x| ((u64::from(x) * 3) >> 32) as i32 - 1))
}
/// A random short one: W times -1 or 1, and zeros, in an order that random numbers give when they
/// are sorted. A fixed net of comparisons sorts them (Batcher's merge exchange).
fn short() -> io::Result<Poly> {
    let mut all = numbers()?;
    for (i, x) in all.iter_mut().enumerate() {
        // The last two bits are 0 or 2 for -1 and 1, and 1 for 0.
        *x = if i < W { *x & !1 } else { *x & !3 | 1 };
    }
    let first = P.next_power_of_two() / 2;
    let mut p = first;
    while p > 0 {
        let (mut q, mut r, mut d) = (first, 0, p);
        loop {
            for i in (0..P - d).filter(|i| i & p == r) {
                let (a, b) = (all[i], all[i + d]);
                (all[i], all[i + d]) = (a.min(b), a.max(b));
            }
            if q == p {
                break;
            }
            (d, r) = (q - p, p);
            q /= 2;
        }
        p /= 2;
    }
    Ok(all.map(|x| (x & 3) as i32 - 1))
}

/// Hash_b of section 3.1.
fn marked(b: u8, parts: &[&[u8]]) -> [u8; 32] {
    let whole = [&[&[b][..]], parts].concat().concat();
    let sum = hash(512, &whole);
    std::array::from_fn(|i| sum[i])
}
/// Section 2.3.7: the ciphertext of an input with its confirmation.
fn encrypt(input: &Poly, public: &Poly, print: &[u8; 32]) -> Vec<u8> {
    let mut out = encode_rounded(&round(&multiply(input, public, field)));
    let input = marked(3, &[&encode_small(input)]);
    out.extend(marked(2, &[&input, print]));
    out
}
fn session(b: u8, input: &[u8], sealed: &[u8]) -> [u8; 32] {
    marked(b, &[&marked(3, &[input]), sealed])
}

/// A private key.
pub struct Private {
    /// f, and 1/g modulo 3.
    secret: Poly,
    other: Poly,
    public: Vec<u8>,
    /// What answers for a ciphertext that is no good.
    reject: [u8; SMALL],
}
impl Drop for Private {
    fn drop(&mut self) {
        for part in [&mut self.secret, &mut self.other] {
            part.fill(0);
            black_box(part);
        }
        bu_sys::wipe(&mut self.reject);
    }
}
impl Private {
    /// Sections 2.3.2 and 2.3.6.
    pub fn new() -> io::Result<Self> {
        let (g, other) = loop {
            let g = small()?;
            if let Some(other) = inverse(&g, three, |x| x) {
                break (g, other);
            }
        };
        let secret = short()?;
        // Short elements all have an inverse.
        let part = inverse(&secret, field, invert).ok_or(io::ErrorKind::InvalidData)?;
        let third = invert(3);
        let h = multiply(&g, &part, field).map(|x| field(x * third));
        Ok(Self {
            secret,
            other,
            public: encode_field(&h),
            reject: super::random()?,
        })
    }
    pub fn public(&self) -> &[u8] {
        &self.public
    }
    /// Section 2.3.8. None for a ciphertext of another size.
    pub fn open(&self, sealed: &[u8]) -> Option<[u8; 32]> {
        if sealed.len() != SEALED {
            return None;
        }
        let c = decode_rounded(&sealed[..SEALED - 32]);
        let e = multiply(&self.secret, &c, field).map(|x| three(field(3 * x)));
        let found = multiply(&self.other, &e, three);
        // An input of another weight becomes a fixed one.
        let weight: i32 = found.iter().map(|x| x & 1).sum();
        let wrong = black_box(-(weight ^ W as i32) >> 31);
        let input: Poly = std::array::from_fn(|i| {
            let fixed = i32::from(i < W);
            found[i] ^ (wrong & (found[i] ^ fixed))
        });
        let print = marked(4, &[&self.public]);
        let again = encrypt(&input, &decode_field(&self.public), &print);
        let good = black_box(u8::from(ct_eq(&again, sealed)));
        let mask = good.wrapping_neg();
        let input = encode_small(&input);
        let input: [u8; SMALL] =
            std::array::from_fn(|i| self.reject[i] ^ (mask & (input[i] ^ self.reject[i])));
        Some(session(good, &input, sealed))
    }
}
/// A secret for the owner of a public key, and its ciphertext. None for a key of another size.
pub fn seal(public: &[u8]) -> io::Result<Option<([u8; 32], Vec<u8>)>> {
    if public.len() != PUBLIC {
        return Ok(None);
    }
    let input = short()?;
    let sealed = encrypt(&input, &decode_field(public), &marked(4, &[public]));
    Ok(Some((session(1, &encode_small(&input), &sealed), sealed)))
}

/// The first known answer of the submission to NIST, and one with a bit that has changed.
#[test]
fn an_answer_of_the_submission() {
    let mut parts = include_str!("sntrup761.txt").split_whitespace();
    let mut part = || {
        let text = parts.next().unwrap();
        let byte = |i| u8::from_str_radix(&text[i..i + 2], 16).unwrap();
        (0..text.len()).step_by(2).map(byte).collect::<Vec<u8>>()
    };
    let (secret, mut sealed, shared) = (part(), part(), part());
    let small = |at: usize| -> Poly {
        std::array::from_fn(|i| i32::from(secret[at + i / 4] >> (2 * (i % 4)) & 3) - 1)
    };
    let public = secret[2 * SMALL..][..PUBLIC].to_vec();
    let own = Private {
        secret: small(0),
        other: small(SMALL),
        reject: std::array::from_fn(|i| secret[2 * SMALL + PUBLIC + i]),
        public: public.clone(),
    };
    assert_eq!(encode_field(&decode_field(&public)), public);
    assert_eq!(own.open(&sealed).unwrap()[..], shared);
    sealed[7] ^= 1;
    let input = own.reject;
    assert_eq!(own.open(&sealed).unwrap(), session(0, &input, &sealed));
}
#[test]
fn a_new_key_opens_what_is_sealed_for_it() {
    for _ in 0..3 {
        let own = Private::new().unwrap();
        assert_eq!(own.public().len(), PUBLIC);
        let weight = own.secret.iter().filter(|x| **x != 0).count();
        assert_eq!(weight, W);
        let (shared, sealed) = seal(own.public()).unwrap().unwrap();
        assert_eq!(own.open(&sealed), Some(shared));
    }
    for x in -(1 << 12)..1 << 12 {
        assert!(three(x).abs() <= 1 && (x - three(x)) % 3 == 0, "{x}");
    }
    for x in (-(1 << 25)..1 << 25)
        .step_by(997)
        .chain([Q / 2, Q / 2 + 1, 5000 * Q - Q / 2])
    {
        assert!(field(x).abs() <= Q / 2 && (x - field(x)) % Q == 0, "{x}");
    }
}
